//! #380: the seek bar's picture routes, through the real router.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

use crate::AppState;
use crate::api::routes::tests::test_state_with_cache_dir;

async fn get(state: &AppState, uri: &str) -> (StatusCode, String, Vec<u8>) {
    let (status, kind, _, body) = get_made(state, uri).await;
    (status, kind, body)
}

/// Also the `x-scrub-made` header.
async fn get_made(state: &AppState, uri: &str) -> (StatusCode, String, String, Vec<u8>) {
    let request = Request::get(uri).body(Body::empty()).unwrap();
    let app = crate::api::router(state.clone(), None);
    let response = app.oneshot(request).await.unwrap();
    let kind = response.headers().get("content-type");
    let kind = kind.map_or(String::new(), |v| v.to_str().unwrap().into());
    let made = response.headers().get("x-scrub-made");
    let made = made.map_or(String::new(), |v| v.to_str().unwrap().into());
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await;
    (status, kind, made, body.unwrap().to_vec())
}

#[tokio::test]
async fn a_kept_strip_is_served_and_an_unknown_one_is_no_content() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state_with_cache_dir(dir.path().into()).await;
    sqlx::query("INSERT INTO playlists (id, name, youtube_url) VALUES (7, 'p', 'u')")
        .execute(&state.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO videos (id, playlist_id, youtube_id, normalized, file_path, audio_file_path) \
         VALUES (42, 7, 'abcdefghijk', 1, 'no.mp4', 'no.flac')",
    )
    .execute(&state.pool)
    .await
    .unwrap();
    std::fs::write(dir.path().join("abcdefghijk_scrub_3.jpg"), b"jpeg").unwrap();

    let (status, ..) = get(&state, "/api/v1/videos/42/scrub/3").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "no tools yet");
    *state.tool_paths.write().await = Some(crate::downloader::tools::ToolPaths {
        ytdlp: "no".into(),
        ffmpeg: "/nowhere/ffmpeg".into(),
        python: None,
        deno: None,
    });
    let (status, kind, made, body) = get_made(&state, "/api/v1/videos/42/scrub/3").await;
    assert_eq!(
        (status, kind.as_str(), made.as_str(), body.as_slice()),
        (StatusCode::OK, "image/jpeg", "false", &b"jpeg"[..])
    );
    for uri in ["/api/v1/videos/42/scrub/10", "/api/v1/videos/1/scrub/at/5"] {
        assert_eq!(get(&state, uri).await.0, StatusCode::NO_CONTENT, "{uri}");
    }
    let (status, ..) = get(&state, "/api/v1/videos/42/scrub/at/5").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "ffmpeg is gone");
}
