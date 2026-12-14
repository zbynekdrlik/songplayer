//! #392 gap 2: an item's own transition into it through the real router:
//! set, cleared, refused, listed, and given to the engine by a tap.

use axum::http::StatusCode;

use super::{one_item, send};
use crate::EngineCommand;
use crate::api::routes::tests::test_state_with_engine_rx;
use crate::presentation::store;

/// The transition a tap of `item` plays with (the engine's PlayVideo).
async fn tapped(
    state: &crate::AppState,
    engine: &mut tokio::sync::mpsc::Receiver<EngineCommand>,
    id: i64,
    item: i64,
    video: i64,
) -> u64 {
    while engine.try_recv().is_ok() {} // the presentations' own pipelines
    let body = format!(r#"{{"video_id":{video},"item_id":{item}}}"#);
    let uri = format!("/api/v1/playlists/{id}/play-video");
    assert_eq!(send(state, "POST", &uri, body.into_bytes()).await.0, 204);
    match engine.try_recv() {
        Ok(EngineCommand::PlayVideo { part, .. }) => part.xfade_ms,
        other => panic!("expected PlayVideo, got {other:?}"),
    }
}

#[tokio::test]
async fn an_items_own_transition_is_set_cleared_and_played() {
    let (state, mut engine) = test_state_with_engine_rx().await;
    let (id, item, video) = one_item(&state, "image", true).await;
    let uri = format!("/api/v1/presentations/{id}/items/{item}/transition");
    let listed = || async { store::items(&state.pool, id).await.unwrap()[0].xfade_ms };
    let put = |body: &str| send(&state, "PUT", &uri, body.as_bytes().to_vec());

    // None of its own: the presentation's (the slideshow's fade, 1 s).
    assert_eq!(listed().await, None);
    assert_eq!(tapped(&state, &mut engine, id, item, video).await, 1_000);

    for (body, own, plays) in [
        (r#"{"xfade_ms":0}"#, Some(0), 0),
        (r#"{"xfade_ms":2500}"#, Some(2_500), 2_500),
        (r#"{"xfade_ms":5000}"#, Some(5_000), 5_000),
        (r#"{"xfade_ms":null}"#, None, 1_000),
        (r#"{"xfade_ms":300}"#, Some(300), 300),
        ("{}", None, 1_000),
    ] {
        assert_eq!(put(body).await.0, StatusCode::NO_CONTENT, "{body}");
        assert_eq!(listed().await, own, "{body}");
        assert_eq!(
            tapped(&state, &mut engine, id, item, video).await,
            plays,
            "{body}"
        );
    }
    assert_eq!(put(r#"{"xfade_ms":700}"#).await.0, StatusCode::NO_CONTENT);
    for body in [
        r#"{"xfade_ms":5001}"#,
        r#"{"xfade_ms":-1}"#,
        r#"{"xfade_ms":"1"}"#,
        r#"{"xfade_ms":1,"x":2}"#,
    ] {
        let (status, _) = put(body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    assert_eq!(listed().await, Some(700), "a refusal stores nothing");
    let other = format!("/api/v1/presentations/{id}/items/{}/transition", item + 1);
    let (status, _) = send(&state, "PUT", &other, br#"{"xfade_ms":1}"#.to_vec()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(
        &state,
        "PUT",
        &format!("/api/v1/presentations/{}/items/{item}/transition", id + 1),
        br#"{"xfade_ms":1}"#.to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another presentation's item");
}

/// The listing carries it (`null` = the presentation's), a video's too.
#[tokio::test]
async fn the_listing_carries_an_items_transition() {
    let (state, _engine) = test_state_with_engine_rx().await;
    let (id, item, _) = one_item(&state, "video", true).await;
    let uri = format!("/api/v1/presentations/{id}");
    let (_, body) = send(&state, "GET", &uri, Vec::new()).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(v["items"][0]["xfade_ms"].is_null(), "{body}");
    let put = format!("{uri}/items/{item}/transition");
    send(&state, "PUT", &put, br#"{"xfade_ms":1500}"#.to_vec()).await;
    let (_, body) = send(&state, "GET", &uri, Vec::new()).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["items"][0]["xfade_ms"], 1500);
}

/// #392 gap 5: a video's end holds its last picture or goes black; a photo
/// stands until the next tap anyway (400); a tap carries it.
#[tokio::test]
async fn a_videos_end_is_set_listed_and_played() {
    let (state, mut engine) = test_state_with_engine_rx().await;
    let (id, item, video) = one_item(&state, "video", true).await;
    let uri = format!("/api/v1/presentations/{id}/items/{item}/end");
    let listed = || async { store::items(&state.pool, id).await.unwrap()[0].end_hold };
    assert!(!listed().await, "black unless set");
    for (body, hold) in [(r#"{"hold":true}"#, true), (r#"{"hold":false}"#, false)] {
        let (status, _) = send(&state, "PUT", &uri, body.as_bytes().to_vec()).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        assert_eq!(listed().await, hold, "{body}");
    }
    send(&state, "PUT", &uri, br#"{"hold":true}"#.to_vec()).await;
    for body in ["{}", r#"{"hold":1}"#, r#"{"hold":true,"x":1}"#] {
        let (status, _) = send(&state, "PUT", &uri, body.as_bytes().to_vec()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    assert!(listed().await, "a refusal stores nothing");
    let other = format!("/api/v1/presentations/{id}/items/{}/end", item + 1);
    let (status, _) = send(&state, "PUT", &other, br#"{"hold":true}"#.to_vec()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    while engine.try_recv().is_ok() {}
    let body = format!(r#"{{"video_id":{video},"item_id":{item}}}"#);
    let play = format!("/api/v1/playlists/{id}/play-video");
    assert_eq!(send(&state, "POST", &play, body.into_bytes()).await.0, 204);
    match engine.try_recv() {
        Ok(EngineCommand::PlayVideo { part, .. }) => assert!(part.hold_end),
        other => panic!("expected PlayVideo, got {other:?}"),
    }

    let (id, photo, _) = one_item(&state, "image", true).await;
    let uri = format!("/api/v1/presentations/{id}/items/{photo}/end");
    let (status, _) = send(&state, "PUT", &uri, br#"{"hold":true}"#.to_vec()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a photo stands anyway");
}

/// #392 gap 5 review: a sound's picture is black, so its end holds nothing
/// worth keeping: refused like a photo's.
#[tokio::test]
async fn a_sounds_end_holds_nothing() {
    let (state, _engine) = test_state_with_engine_rx().await;
    let (id, sound, _) = one_item(&state, "audio", true).await;
    let uri = format!("/api/v1/presentations/{id}/items/{sound}/end");
    let (status, _) = send(&state, "PUT", &uri, br#"{"hold":true}"#.to_vec()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!store::items(&state.pool, id).await.unwrap()[0].end_hold);
}

/// #392 gap 2 review: while the slideshow runs, a photo's own transition is
/// shorter than its time, the slideshow's own rule (a photo still fading in
/// when it ends hands the next one its raw picture, a jump); off, it stands
/// until the next tap and keeps the whole transition.
#[tokio::test]
async fn a_photos_own_transition_stays_shorter_than_its_slideshow_time() {
    use sp_core::presentation_slideshow::Slideshow;
    let (state, mut engine) = test_state_with_engine_rx().await;
    let (id, photo, video) = one_item(&state, "image", true).await;
    let uri = format!("/api/v1/presentations/{id}/items/{photo}/transition");
    let (status, _) = send(&state, "PUT", &uri, br#"{"xfade_ms":3000}"#.to_vec()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let show = |on| Slideshow {
        on,
        slide_ms: 2_000,
        fade_ms: 500,
        looped: false,
    };
    crate::presentation::slideshow::set(&state.pool, id, show(true))
        .await
        .unwrap();
    assert_eq!(tapped(&state, &mut engine, id, photo, video).await, 1_999);
    crate::presentation::slideshow::set(&state.pool, id, show(false))
        .await
        .unwrap();
    assert_eq!(tapped(&state, &mut engine, id, photo, video).await, 3_000);
}

/// Review round 2: a sound stored to hold (set before the refusal) plays
/// without holding: its picture is black.
#[tokio::test]
async fn a_sound_stored_to_hold_plays_without_holding() {
    let (state, mut engine) = test_state_with_engine_rx().await;
    let (id, sound, video) = one_item(&state, "audio", true).await;
    assert!(
        store::set_end_hold(&state.pool, id, sound, true)
            .await
            .unwrap()
    );
    while engine.try_recv().is_ok() {}
    let body = format!(r#"{{"video_id":{video},"item_id":{sound}}}"#);
    let play = format!("/api/v1/playlists/{id}/play-video");
    assert_eq!(send(&state, "POST", &play, body.into_bytes()).await.0, 204);
    match engine.try_recv() {
        Ok(EngineCommand::PlayVideo { part, .. }) => assert!(!part.hold_end),
        other => panic!("expected PlayVideo, got {other:?}"),
    }
}
