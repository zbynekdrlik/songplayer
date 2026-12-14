//! #378: `PUT /api/v1/presentations/{id}/slideshow` through the real router,
//! and the slideshow on `GET /api/v1/presentations/{id}`.

use axum::http::StatusCode;

use super::{json, made, one_item, send};
use crate::EngineCommand;
use crate::api::routes::tests::{test_state, test_state_with_engine_rx};

fn uri(id: i64) -> String {
    format!("/api/v1/presentations/{id}/slideshow")
}

#[tokio::test]
async fn the_slideshow_is_stored_whole_and_listed() {
    let state = test_state().await;
    let id = made(&state, "fotky afrika").await;
    let get = format!("/api/v1/presentations/{id}");
    let (_, view) = json(&state, "GET", &get, "").await;
    assert_eq!(
        view["slideshow"],
        serde_json::json!({"on": false, "slide_ms": 5000, "fade_ms": 1000, "loop": false})
    );
    let body = r#"{"on":true,"slide_ms":5000,"fade_ms":1000,"loop":true}"#;
    let (status, _) = send(&state, "PUT", &uri(id), body.into()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, view) = json(&state, "GET", &get, "").await;
    assert_eq!(
        view["slideshow"],
        serde_json::json!({"on": true, "slide_ms": 5000, "fade_ms": 1000, "loop": true})
    );
}

#[tokio::test]
async fn a_time_out_of_range_or_a_bad_body_is_refused_and_stores_nothing() {
    let state = test_state().await;
    let id = made(&state, "p").await;
    for (body, why) in [
        (
            r#"{"on":true,"slide_ms":500,"fade_ms":0,"loop":false}"#,
            "a photo stands 1 s to 1 h",
        ),
        (
            r#"{"on":true,"slide_ms":5000,"fade_ms":6000,"loop":false}"#,
            "the crossfade is at most 5 s and shorter than a photo's time",
        ),
    ] {
        let (status, text) = send(&state, "PUT", &uri(id), body.into()).await;
        assert_eq!((status, text.as_str()), (StatusCode::BAD_REQUEST, why));
    }
    for body in [
        r#"{"on":true}"#,
        r#"{"on":true,"slide_ms":5000,"fade_ms":1000,"loop":true,"x":1}"#,
    ] {
        let (status, _) = send(&state, "PUT", &uri(id), body.into()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let stored = crate::presentation::slideshow::get(&state.pool, id).await;
    assert_eq!(stored.unwrap(), Some(Default::default()), "nothing stored");
    let ok = r#"{"on":true,"slide_ms":5000,"fade_ms":1000,"loop":true}"#;
    let (status, _) = send(&state, "PUT", &uri(id + 99), ok.into()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// #392: a tap with the slideshow OFF crossfades by the presentation's
/// fade too (its transition for every switch); the photo stands until the
/// next tap.
#[tokio::test]
async fn a_tap_with_the_slideshow_off_crossfades_by_its_fade() {
    let (state, mut engine) = test_state_with_engine_rx().await;
    let (id, picture, video) = one_item(&state, "image", true).await;
    let body = r#"{"on":false,"slide_ms":4000,"fade_ms":600,"loop":false}"#;
    assert_eq!(
        send(&state, "PUT", &uri(id), body.into()).await.0,
        StatusCode::NO_CONTENT
    );
    while engine.try_recv().is_ok() {} // the presentation's own pipeline
    let play = format!(r#"{{"video_id":{video},"item_id":{picture}}}"#);
    let path = format!("/api/v1/playlists/{id}/play-video");
    assert_eq!(
        send(&state, "POST", &path, play.into_bytes()).await.0,
        StatusCode::NO_CONTENT
    );
    match engine.try_recv() {
        Ok(EngineCommand::PlayVideo { part, .. }) => {
            let got = (part.still, part.item, part.xfade_ms);
            assert_eq!(got, (true, Some(picture), 600));
            assert!(part.trim.end_ms > Some(4_000), "stands until the next tap");
        }
        other => panic!("expected PlayVideo, got {other:?}"),
    }
}

/// A tap with the slideshow on: the photo stands the slide time and
/// crossfades in; the part names its item.
#[tokio::test]
async fn a_tap_takes_the_slideshow_s_part() {
    let (state, mut engine) = test_state_with_engine_rx().await;
    let (id, picture, video) = one_item(&state, "image", true).await;
    let body = r#"{"on":true,"slide_ms":4000,"fade_ms":800,"loop":true}"#;
    assert_eq!(
        send(&state, "PUT", &uri(id), body.into()).await.0,
        StatusCode::NO_CONTENT
    );
    while engine.try_recv().is_ok() {} // the presentation's own pipeline
    let play = format!(r#"{{"video_id":{video},"item_id":{picture}}}"#);
    let path = format!("/api/v1/playlists/{id}/play-video");
    assert_eq!(
        send(&state, "POST", &path, play.into_bytes()).await.0,
        StatusCode::NO_CONTENT
    );
    match engine.try_recv() {
        Ok(EngineCommand::PlayVideo { part, .. }) => {
            let got = (part.trim.end_ms, part.still, part.item, part.xfade_ms);
            assert_eq!(got, (Some(4_000), true, Some(picture), 800));
        }
        other => panic!("expected PlayVideo, got {other:?}"),
    }
}
