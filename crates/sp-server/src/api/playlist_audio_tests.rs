//! #242 `GET`/`PUT /api/v1/playlists/{id}/audio` through the real router:
//! the row and the live register follow a valid PUT, a refused one writes
//! nothing, an unknown playlist is 404.
//! Wired via `#[cfg(test)] #[path = "playlist_audio_tests.rs"] mod tests;`.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use sp_core::audio_fx::{BandKind, EqBand, PlaylistFx};
use tower::ServiceExt;

use crate::AppState;
use crate::api::routes::tests::{app, test_state};
use crate::db::models_playlist_fx::get_playlist_fx;
use crate::playback::playlist_fx::global;

async fn state_with(id: i64) -> AppState {
    let state = test_state().await;
    sqlx::query("INSERT INTO playlists (id, name, youtube_url) VALUES (?, 'p', ?)")
        .bind(id)
        .bind(format!("u{id}"))
        .execute(&state.pool)
        .await
        .unwrap();
    state
}

async fn send(state: &AppState, method: &str, uri: &str, body: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app(state.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

fn shaped() -> PlaylistFx {
    PlaylistFx {
        gain_db: -7.5,
        eq: vec![EqBand {
            kind: BandKind::LowShelf,
            freq_hz: 150.0,
            gain_db: -18.0,
            q: 0.707,
            enabled: true,
        }],
    }
}

#[tokio::test]
async fn a_valid_put_writes_the_row_then_the_live_register() {
    let id = 242_001;
    let state = state_with(id).await;
    let before = global().slot(id).generation();
    let (status, _) = send(
        &state,
        "PUT",
        &format!("/api/v1/playlists/{id}/audio"),
        r#"{"gain_db":-7.5,"eq":[{"kind":"low_shelf","freq_hz":150,"gain_db":-18,"q":0.707}]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        get_playlist_fx(&state.pool, id).await.unwrap(),
        Some(shaped())
    );
    let (generation, live) = global().slot(id).read();
    assert_eq!((generation, live), (before + 1, shaped()));
    let (status, body) = send(&state, "GET", &format!("/api/v1/playlists/{id}/audio"), "").await;
    assert_eq!(status, StatusCode::OK);
    let view: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(view["gain_db"], -7.5);
    assert_eq!(view["eq"][0]["kind"], "low_shelf");
    assert_eq!(view["eq"][0]["freq_hz"], 150.0);
    assert_eq!(view["eq"][0]["enabled"], true);
    assert_eq!(view["generation"], before + 1);
}

/// A body that does not read, an unknown field or a value past a limit is
/// 400 with its reason, and neither the row nor the register moves.
#[tokio::test]
async fn a_refused_put_writes_nothing_and_names_the_reason() {
    let id = 242_002;
    let state = state_with(id).await;
    let before = global().slot(id).generation();
    for (body, reason) in [
        ("not json", "audio body"),
        (r#"{"gain_db":0,"bands":[]}"#, "unknown field"),
        (r#"{"gain_db":-31}"#, "audio_gain_db -31 is outside"),
        (
            r#"{"eq":[{"kind":"peak","freq_hz":19}]}"#,
            "audio_eq band 0: freq_hz 19 is outside",
        ),
        (r#"{"eq":[{"kind":"wobble","freq_hz":100}]}"#, "audio body"),
    ] {
        let (status, text) = send(
            &state,
            "PUT",
            &format!("/api/v1/playlists/{id}/audio"),
            body,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(text.contains(reason), "{body}: {text}");
    }
    assert_eq!(
        get_playlist_fx(&state.pool, id).await.unwrap(),
        Some(PlaylistFx::default())
    );
    assert_eq!(global().slot(id).generation(), before);
}

#[tokio::test]
async fn an_unknown_playlist_is_404_both_ways() {
    let state = test_state().await;
    let (status, _) = send(&state, "GET", "/api/v1/playlists/242999/audio", "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let before = global().slot(242_999).generation();
    let (status, _) = send(
        &state,
        "PUT",
        "/api/v1/playlists/242999/audio",
        r#"{"gain_db":-3}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(global().slot(242_999).generation(), before, "nothing set");
}

/// #278: a PUT writes the row and the live register under ONE lock
/// (`WRITES`), so two overlapping PUTs never leave the register a step
/// behind the row. While another write holds the lock, a PUT writes
/// neither; once it is released, both.
#[tokio::test]
async fn a_put_writes_the_row_and_the_register_under_one_lock() {
    let id = 242_004;
    let state = state_with(id).await;
    let before = global().slot(id).generation();
    let held = super::WRITES.lock().await;
    let put = tokio::spawn({
        let state = state.clone();
        async move {
            send(
                &state,
                "PUT",
                &format!("/api/v1/playlists/{id}/audio"),
                r#"{"gain_db":-7.5,"eq":[{"kind":"low_shelf","freq_hz":150,"gain_db":-18,"q":0.707}]}"#,
            )
            .await
        }
    });
    // The safe direction: correct code cannot write while the lock is held.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(
        global().slot(id).generation(),
        before,
        "the register moved while another write held the lock"
    );
    assert_ne!(
        get_playlist_fx(&state.pool, id).await.unwrap(),
        Some(shaped()),
        "the row moved while another write held the lock"
    );
    drop(held);
    let (status, _) = put.await.unwrap();
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        get_playlist_fx(&state.pool, id).await.unwrap(),
        Some(shaped())
    );
    assert_eq!(global().slot(id).read(), (before + 1, shaped()));
}

/// #355: under `audio_fx_profile` = `pp` with PP's copy, GET names the copy
/// and `source` `pp`; a PUT writes SNV's own row but the copy keeps playing.
/// Back under `snv` the row plays as before.
#[tokio::test]
async fn under_pp_a_put_writes_the_row_and_the_copy_keeps_playing() {
    use sp_core::audio_fx_profile::SETTING_AUDIO_FX_PROFILE;
    let id = 355_001;
    let state = state_with(id).await;
    let uri = format!("/api/v1/playlists/{id}/audio");
    let (_, body) = send(&state, "GET", &uri, "").await;
    let view: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(view["active_profile"], "snv");
    assert_eq!(view["source"], "snv");
    assert!(view["pp"].is_null());

    let copy = PlaylistFx {
        gain_db: -12.0,
        eq: Vec::new(),
    };
    crate::db::models_playlist_fx_profiles::replace_profile(
        &state.pool,
        "pp",
        "pp",
        4_242,
        &[(id, copy.clone())],
        &[],
    )
    .await
    .unwrap();
    crate::db::models::set_setting(&state.pool, SETTING_AUDIO_FX_PROFILE, "pp")
        .await
        .unwrap();
    global().set(id, copy.clone());
    let before = global().slot(id).generation();
    let shelf =
        r#"{"gain_db":-7.5,"eq":[{"kind":"low_shelf","freq_hz":150,"gain_db":-18,"q":0.707}]}"#;
    let (status, _) = send(&state, "PUT", &uri, shelf).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        get_playlist_fx(&state.pool, id).await.unwrap(),
        Some(shaped())
    );
    assert_eq!(
        global().slot(id).read(),
        (before, copy),
        "PP's copy keeps playing"
    );

    let (_, body) = send(&state, "GET", &uri, "").await;
    let view: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(view["active_profile"], "pp");
    assert_eq!(view["source"], "pp");
    assert_eq!(view["gain_db"], -7.5, "the row: SNV's own set");
    assert_eq!(view["pp"]["gain_db"], -12.0);
    assert_eq!(view["pp"]["received_at_ms"], 4_242);
    assert_eq!(view["pp"]["from_node"], "pp");

    crate::db::models::set_setting(&state.pool, SETTING_AUDIO_FX_PROFILE, "snv")
        .await
        .unwrap();
    let (status, _) = send(&state, "PUT", &uri, shelf).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(global().slot(id).read(), (before + 1, shaped()));
}
