//! #392 gap 3: an item's placement mode through the real router: set,
//! refused, listed, and given to the engine by a tap, a photo's and a
//! video's alike (`fit` by default).

use axum::http::StatusCode;
use sp_core::fit::Place;
use sp_core::presentation_trim::PLACE_REFUSAL;

use super::{one_item, send};
use crate::EngineCommand;
use crate::api::routes::tests::test_state_with_engine_rx;
use crate::presentation::store;

/// The mode a tap of `item` plays with (the engine's PlayVideo).
async fn tapped(
    state: &crate::AppState,
    engine: &mut tokio::sync::mpsc::Receiver<EngineCommand>,
    id: i64,
    item: i64,
    video: i64,
) -> Place {
    while engine.try_recv().is_ok() {} // the presentations' own pipelines
    let body = format!(r#"{{"video_id":{video},"item_id":{item}}}"#);
    let uri = format!("/api/v1/playlists/{id}/play-video");
    assert_eq!(send(state, "POST", &uri, body.into_bytes()).await.0, 204);
    match engine.try_recv() {
        Ok(EngineCommand::PlayVideo { part, .. }) => part.place,
        other => panic!("expected PlayVideo, got {other:?}"),
    }
}

#[tokio::test]
async fn an_items_placement_is_set_listed_and_played() {
    let (state, mut engine) = test_state_with_engine_rx().await;
    for kind in ["image", "video"] {
        let (id, item, video) = one_item(&state, kind, true).await;
        let uri = format!("/api/v1/presentations/{id}/items/{item}/fit");
        let listed = || async { store::items(&state.pool, id).await.unwrap()[0].fit };
        let put = |body: &str| send(&state, "PUT", &uri, body.as_bytes().to_vec());

        // The whole picture unless set (#388: a photo as before).
        assert_eq!(listed().await, "fit", "{kind}");
        let plays = tapped(&state, &mut engine, id, item, video).await;
        assert_eq!(plays, Place::Fit, "{kind}");
        for (name, place) in [
            ("fill", Place::Fill),
            ("stretch", Place::Stretch),
            ("fit", Place::Fit),
            ("fill", Place::Fill),
        ] {
            let body = format!(r#"{{"fit":"{name}"}}"#);
            assert_eq!(put(&body).await.0, StatusCode::NO_CONTENT, "{kind} {body}");
            assert_eq!(listed().await, name, "{kind} {body}");
            let plays = tapped(&state, &mut engine, id, item, video).await;
            assert_eq!(plays, place, "{kind} {body}");
        }
        for body in [
            r#"{"fit":"cover"}"#,
            r#"{"fit":"Fill"}"#,
            r#"{"fit":""}"#,
            r#"{"fit":1}"#,
            "{}",
            r#"{"fit":"fit","x":1}"#,
        ] {
            let (status, text) = put(body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{kind} {body}");
            if body.contains("cover") {
                assert_eq!(text, PLACE_REFUSAL, "the Slovak refusal");
            }
        }
        assert_eq!(listed().await, "fill", "{kind}: a refusal stores nothing");
        let other = format!("/api/v1/presentations/{id}/items/{}/fit", item + 1);
        let (status, _) = send(&state, "PUT", &other, br#"{"fit":"fit"}"#.to_vec()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{kind}");
    }
}

/// The listing carries the mode by its name.
#[tokio::test]
async fn the_listing_carries_an_items_placement() {
    let (state, _engine) = test_state_with_engine_rx().await;
    let (id, item, _) = one_item(&state, "video", true).await;
    let uri = format!("/api/v1/presentations/{id}/items/{item}/fit");
    send(&state, "PUT", &uri, br#"{"fit":"stretch"}"#.to_vec()).await;
    let (status, body) = send(
        &state,
        "GET",
        &format!("/api/v1/presentations/{id}"),
        vec![],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["items"][0]["fit"], "stretch");
}
