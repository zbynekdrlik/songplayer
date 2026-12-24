//! #362: `/api/v1/presentations` through the real router.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

use crate::AppState;
use crate::api::routes::tests::{app, test_state};

async fn send(state: &AppState, method: &str, uri: &str, body: Vec<u8>) -> (StatusCode, String) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body))
        .unwrap();
    let response = app(state.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

async fn json(
    state: &AppState,
    method: &str,
    uri: &str,
    body: &str,
) -> (StatusCode, serde_json::Value) {
    let (status, text) = send(state, method, uri, body.as_bytes().to_vec()).await;
    (
        status,
        serde_json::from_str(&text).unwrap_or(serde_json::Value::Null),
    )
}

async fn made(state: &AppState, name: &str) -> i64 {
    let (status, body) = json(
        state,
        "POST",
        "/api/v1/presentations",
        &format!(r#"{{"name":"{name}"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_i64().unwrap()
}

#[tokio::test]
async fn a_presentation_is_made_listed_and_read() {
    let state = test_state().await;
    let id = made(&state, "Kázeň").await;
    let (status, all) = json(&state, "GET", "/api/v1/presentations", "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        all,
        serde_json::json!([{"id": id, "name": "Kázeň", "items": 0}])
    );
    let (status, one) = json(&state, "GET", &format!("/api/v1/presentations/{id}"), "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(one["items"], serde_json::json!([]));
    assert_eq!(one["imports"], serde_json::json!([]));
    let (status, _) = json(&state, "GET", "/api/v1/presentations/999", "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_bad_name_or_body_is_refused() {
    let state = test_state().await;
    let (status, _) = send(
        &state,
        "POST",
        "/api/v1/presentations",
        br#"{"name":"  "}"#.to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, text) = send(
        &state,
        "POST",
        "/api/v1/presentations",
        br#"{"name":"a","x":1}"#.to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(text.contains("unknown field"), "{text}");
    made(&state, "dup").await;
    let (status, _) = send(
        &state,
        "POST",
        "/api/v1/presentations",
        br#"{"name":"dup"}"#.to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn an_upload_goes_in_parts_and_waits_for_ffmpeg() {
    let state = test_state().await;
    let id = made(&state, "u").await;
    let bytes = b"tiny clip".to_vec();
    let (status, start) = json(
        &state,
        "POST",
        &format!("/api/v1/presentations/{id}/uploads"),
        &format!(r#"{{"name":"klip.mp4","size":{}}}"#, bytes.len()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{start}");
    assert_eq!(start["chunk_size"], 8 * 1024 * 1024);
    assert_eq!(start["parts"], 1);
    let uid = start["upload_id"].as_str().unwrap().to_string();
    let part = format!("/api/v1/presentations/{id}/uploads/{uid}/0");
    let (status, _) = send(&state, "PUT", &part, b"short".to_vec()).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a part of the wrong length"
    );
    let (status, _) = send(&state, "PUT", &part, bytes.clone()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = send(
        &state,
        "PUT",
        &format!("/api/v1/presentations/{id}/uploads/nope/0"),
        bytes.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let done = format!("/api/v1/presentations/{id}/uploads/{uid}/done");
    let (status, _) = send(&state, "POST", &done, br#"{"sha256":"00"}"#.to_vec()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a wrong sha256");
    let sha = crate::test_item::hex(&Sha256::digest(&bytes));
    let (status, text) = send(
        &state,
        "POST",
        &done,
        format!(r#"{{"sha256":"{sha}"}}"#).into_bytes(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "no tools in the test state: {text}"
    );
    let (status, _) = send(
        &state,
        "POST",
        &done,
        format!(r#"{{"sha256":"{sha}"}}"#).into_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a finished upload is gone");
    let (status, _) = json(
        &state,
        "POST",
        "/api/v1/presentations/999/uploads",
        r#"{"name":"a","size":1}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_bad_youtube_link_is_refused() {
    let state = test_state().await;
    let id = made(&state, "y").await;
    let (status, _) = send(
        &state,
        "POST",
        &format!("/api/v1/presentations/{id}/youtube"),
        br#"{"url":"https://example.com/x"}"#.to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn items_are_reordered_renamed_and_removed() {
    let state = test_state().await;
    let id = made(&state, "i").await;
    let mut ids = Vec::new();
    for n in 0..2 {
        let video: i64 = sqlx::query_scalar(
            "INSERT INTO videos (playlist_id, youtube_id, normalized) VALUES (?, ?, 1) RETURNING id",
        )
        .bind(id)
        .bind(format!("up00000000{n}"))
        .fetch_one(&state.pool)
        .await
        .unwrap();
        ids.push(
            crate::presentation::store::add_item(
                &state.pool,
                id,
                video,
                "image",
                &format!("t{n}"),
                "f",
                1,
            )
            .await
            .unwrap(),
        );
    }
    let order = format!("/api/v1/presentations/{id}/order");
    let (status, _) = send(
        &state,
        "PUT",
        &order,
        format!(r#"{{"items":[{}]}}"#, ids[1]).into_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(
        &state,
        "PUT",
        &order,
        format!(r#"{{"items":[{},{}]}}"#, ids[1], ids[0]).into_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let item = format!("/api/v1/presentations/{id}/items/{}", ids[0]);
    let (status, _) = send(
        &state,
        "PATCH",
        &item,
        r#"{"title":"Kázeň 14/12"}"#.as_bytes().to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = send(&state, "PATCH", &item, br#"{"title":""}"#.to_vec()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, view) = json(&state, "GET", &format!("/api/v1/presentations/{id}"), "").await;
    let titles: Vec<&str> = view["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["t1", "Kázeň 14/12"]);
    let (status, _) = send(&state, "DELETE", &item, Vec::new()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = send(&state, "DELETE", &item, Vec::new()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, view) = json(&state, "GET", &format!("/api/v1/presentations/{id}"), "").await;
    assert_eq!(view["items"].as_array().unwrap().len(), 1);
}

/// An import's state is listed on its own presentation only; a failure
/// stays [`super::FAILED_KEPT`], then leaves the list.
#[test]
fn an_imports_state_is_listed_on_its_presentation_and_a_failure_ages_out() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let state = |uid: &str, pid: i64, failed: Option<Instant>| super::ImportState {
        upload_id: uid.to_string(),
        presentation_id: pid,
        name: format!("{uid}.mp4"),
        state: if failed.is_some() {
            "failed"
        } else {
            "importing"
        },
        error: failed.map(|_| "boom".to_string()),
        failed_at: failed,
        order_ms: 0,
    };
    {
        let mut all = super::imports().lock().unwrap();
        all.insert("t-a".into(), state("t-a", 9_901, None));
        all.insert("t-b".into(), state("t-b", 9_901, Some(now)));
        all.insert("t-c".into(), state("t-c", 9_902, None));
    }
    let listed: Vec<String> = super::imports_of(9_901, now)
        .into_iter()
        .map(|i| i.upload_id)
        .collect();
    assert_eq!(listed, ["t-a", "t-b"]);
    let later = now + super::FAILED_KEPT - Duration::from_secs(1);
    assert_eq!(
        super::imports_of(9_901, later).len(),
        2,
        "still within the time kept"
    );
    let aged = super::imports_of(9_901, now + super::FAILED_KEPT);
    assert_eq!(
        aged.iter()
            .map(|i| i.upload_id.as_str())
            .collect::<Vec<_>>(),
        ["t-a"]
    );
    assert_eq!(super::imports_of(9_902, now).len(), 1);
    super::imports()
        .lock()
        .unwrap()
        .retain(|k, _| !k.starts_with("t-"));
}

/// The uploads are listed in the order they were sent: `u<pid>-<n>` by its
/// number, never as text (the owner, 11.12.2026: `u20708-10` … `-33` listed
/// before `-3` … `-9`, his photos "not in order").
#[test]
fn the_imports_are_listed_in_the_order_they_were_sent() {
    let state = |uid: &str| super::ImportState {
        upload_id: uid.to_string(),
        presentation_id: 9_903,
        name: format!("{uid}.jpg"),
        state: "waiting",
        error: None,
        failed_at: None,
        order_ms: 0,
    };
    {
        let mut all = super::imports().lock().unwrap();
        for n in [3, 9, 10, 11, 2, 33, 4] {
            let uid = format!("o7-{n}");
            all.insert(uid.clone(), state(&uid));
        }
    }
    let listed: Vec<String> = super::imports_of(9_903, std::time::Instant::now())
        .into_iter()
        .map(|i| i.upload_id)
        .collect();
    super::imports()
        .lock()
        .unwrap()
        .retain(|k, _| !k.starts_with("o7-"));
    assert_eq!(
        listed,
        ["o7-2", "o7-3", "o7-4", "o7-9", "o7-10", "o7-11", "o7-33"]
    );
}

/// Only an import's own temps (`pres-*.importing-*`) are cleared; a song
/// file or any other name stays.
#[test]
fn only_an_imports_temps_are_cleared() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "pres-up012345678.importing-video",
        "pres-up012345678.importing-audio",
        "Song_Artist_abc_normalized_video.mp4",
        "song.importing-video",
        "pres-notes.txt",
    ] {
        std::fs::write(dir.path().join(name), b"x").unwrap();
    }
    assert_eq!(super::clear_import_temps(dir.path()), 2);
    let mut left: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [
            "Song_Artist_abc_normalized_video.mp4",
            "pres-notes.txt",
            "song.importing-video"
        ]
    );
    assert_eq!(super::clear_import_temps(&dir.path().join("none")), 0);
}

/// A store that fails answers 500 (never an empty 200).
#[tokio::test]
async fn a_failing_store_answers_500() {
    let state = test_state().await;
    let id = made(&state, "f").await;
    sqlx::query("DROP TABLE presentation_items")
        .execute(&state.pool)
        .await
        .unwrap();
    let (status, _) = json(&state, "GET", "/api/v1/presentations", "").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let (status, _) = json(&state, "GET", &format!("/api/v1/presentations/{id}"), "").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

/// A whole 8 MiB part passes the part route's body limit; a body over it
/// is refused before the handler (413).
#[tokio::test]
async fn a_whole_part_passes_the_body_limit_and_more_is_refused() {
    use crate::presentation::upload::{CHUNK, PART_BODY_LIMIT};
    assert_eq!((CHUNK, PART_BODY_LIMIT), (8_388_608, 8_389_632));
    let state = test_state().await;
    let id = made(&state, "big").await;
    let (_, start) = json(
        &state,
        "POST",
        &format!("/api/v1/presentations/{id}/uploads"),
        &format!(r#"{{"name":"big.mp4","size":{}}}"#, CHUNK + 10),
    )
    .await;
    let uid = start["upload_id"].as_str().unwrap().to_string();
    let part = format!("/api/v1/presentations/{id}/uploads/{uid}/0");
    let (status, _) = send(&state, "PUT", &part, vec![5u8; CHUNK as usize]).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "a whole part");
    let (status, _) = send(&state, "PUT", &part, vec![5u8; PART_BODY_LIMIT + 1]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    // 8 MiB no test needs any more.
    let data = state.cache_dir.parent().unwrap();
    std::fs::remove_file(data.join("uploads").join(format!("{uid}.part"))).unwrap();
}

/// One item of `kind` in a new presentation; its video row `ready` or not.
async fn one_item(state: &AppState, kind: &str, ready: bool) -> (i64, i64, i64) {
    let id = made(state, &format!("t-{kind}")).await;
    let video: i64 = sqlx::query_scalar(
        "INSERT INTO videos (playlist_id, youtube_id, normalized, file_path) \
         VALUES (?, 'up000000077', ?, '/nowhere/v.mp4') RETURNING id",
    )
    .bind(id)
    .bind(ready as i64)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    let item = crate::presentation::store::add_item(&state.pool, id, video, kind, "t", "f", 1)
        .await
        .unwrap();
    (id, item, video)
}

#[tokio::test]
async fn a_thumbnail_is_asked_only_of_an_item_with_a_made_picture() {
    let state = test_state().await;
    let (id, item, _) = one_item(&state, "image", true).await;
    let (status, text) = send(
        &state,
        "GET",
        &format!("/api/v1/presentations/{id}/items/{item}/thumb"),
        vec![],
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "no tools yet: {text}"
    );
    let (status, _) = send(
        &state,
        "GET",
        &format!("/api/v1/presentations/{id}/items/999/thumb"),
        vec![],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no such item");
    let (status, _) = send(
        &state,
        "GET",
        &format!("/api/v1/presentations/999/items/{item}/thumb"),
        vec![],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no such presentation");

    let (id, item, _) = one_item(&state, "audio", true).await;
    let (status, text) = send(
        &state,
        "GET",
        &format!("/api/v1/presentations/{id}/items/{item}/thumb"),
        vec![],
    )
    .await;
    assert_eq!(
        (status, text.as_str()),
        (StatusCode::NOT_FOUND, "a sound has no picture")
    );

    let (id, item, _) = one_item(&state, "youtube", false).await;
    let (status, text) = send(
        &state,
        "GET",
        &format!("/api/v1/presentations/{id}/items/{item}/thumb"),
        vec![],
    )
    .await;
    assert_eq!(
        (status, text.as_str()),
        (StatusCode::NOT_FOUND, "the item is not made yet")
    );
}

#[tokio::test]
async fn removing_an_items_last_reference_deletes_its_thumbnail() {
    let tmp = tempfile::tempdir().unwrap();
    let state =
        crate::api::routes::tests::test_state_with_cache_dir(tmp.path().join("cache")).await;
    let (id, item, video) = one_item(&state, "image", true).await;
    let thumbs = tmp.path().join("thumbs");
    std::fs::create_dir_all(&thumbs).unwrap();
    let file = crate::presentation::thumb::path(&thumbs, video);
    std::fs::write(&file, b"jpeg").unwrap();
    let (status, _) = send(
        &state,
        "DELETE",
        &format!("/api/v1/presentations/{id}/items/{item}"),
        vec![],
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!file.exists(), "the thumbnail went with its video row");
}

#[tokio::test]
async fn a_thumbnail_of_a_video_another_item_still_uses_is_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let state =
        crate::api::routes::tests::test_state_with_cache_dir(tmp.path().join("cache")).await;
    let (id, item, video) = one_item(&state, "image", true).await;
    crate::presentation::store::add_item(&state.pool, id, video, "image", "again", "f", 1)
        .await
        .unwrap();
    let thumbs = tmp.path().join("thumbs");
    std::fs::create_dir_all(&thumbs).unwrap();
    let file = crate::presentation::thumb::path(&thumbs, video);
    std::fs::write(&file, b"jpeg").unwrap();
    let (status, _) = send(
        &state,
        "DELETE",
        &format!("/api/v1/presentations/{id}/items/{item}"),
        vec![],
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(file.exists(), "the other item still shows it");
}

#[tokio::test]
async fn the_first_thumbnail_asked_sweeps_thumbnails_of_videos_that_are_gone() {
    let tmp = tempfile::tempdir().unwrap();
    let state =
        crate::api::routes::tests::test_state_with_cache_dir(tmp.path().join("cache")).await;
    let (id, item, video) = one_item(&state, "audio", true).await;
    let thumbs = tmp.path().join("thumbs");
    std::fs::create_dir_all(&thumbs).unwrap();
    let kept = crate::presentation::thumb::path(&thumbs, video);
    let orphan = crate::presentation::thumb::path(&thumbs, video + 1000);
    std::fs::write(&kept, b"jpeg").unwrap();
    std::fs::write(&orphan, b"jpeg").unwrap();
    let uri = format!("/api/v1/presentations/{id}/items/{item}/thumb");
    let (status, _) = send(&state, "GET", &uri, vec![]).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a sound has no picture");
    assert!(!orphan.exists(), "a thumbnail whose video is gone is swept");
    assert!(kept.exists(), "a thumbnail of a living video is kept");
    // Once per folder: a later orphan stays until the next start.
    std::fs::write(&orphan, b"jpeg").unwrap();
    let (status, _) = send(&state, "GET", &uri, vec![]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(orphan.exists());
}

/// #362: an import is the operator's — it never queues behind background
/// heavy work (a CPU-idle stem separation of a 2 h video held the heavy slot
/// for the whole post-deploy upload, SNV 8.12.2026). It runs one at a time on
/// its own, checks the memory floor itself and keeps the heavy children's
/// containment (`ContainedFfmpeg`).
#[test]
fn an_import_never_queues_behind_background_heavy_work() {
    let src = std::fs::read_to_string(format!(
        "{}/src/api/presentations.rs",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
    .replace("\r\n", "\n");
    let start = src.find("async fn run_import(").expect("run_import");
    let body = &src[start..start + src[start..].find("\n}\n").expect("its end")];
    assert!(
        !body.contains("acquire_slot_for_spawn"),
        "an import must not wait for the heavy slot"
    );
    assert!(body.contains("ONE_IMPORT.lock()"), "one import at a time");
    let floor = body
        .find("heavy_slot::wait_for_memory_floor(\"presentation import\", floor)")
        .expect("the import checks the memory floor");
    let run = body.find("let done = import(").expect("the import itself");
    assert!(floor < run, "the floor is checked before the import runs");
    assert!(
        body.contains("let floor = crate::lyrics::heavy_slot::IMPORT_MIN_FREE_BYTES;"),
        "an import's own floor, not the ML one"
    );
    assert!(
        body.contains("refresh_containment"),
        "its ffmpeg stays contained"
    );
}

/// #376: an item's points (a child module over these helpers).
#[path = "presentations_tests_trim.rs"]
mod trim;

/// #378: the slideshow route (a child module over these helpers).
#[path = "presentations_tests_slideshow.rs"]
mod slideshow;

/// #392 gap 2: an item's own transition (a child module over these helpers).
#[path = "presentations_tests_transition.rs"]
mod transition;

/// #392 gap 3: an item's placement mode (a child module over these helpers).
#[path = "presentations_tests_fit.rs"]
mod fit;

/// #415: a web page as an item (a child module over these helpers).
#[path = "presentations_tests_web.rs"]
mod web;

/// #415: an NDI input as an item.
#[path = "presentations_tests_ndi.rs"]
mod ndi;
