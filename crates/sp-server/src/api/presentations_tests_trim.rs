//! #376: an item's points through the real router: set, refused, listed, and
//! given to the engine by the tap's play-video. A child of
//! `presentations_tests.rs`, reusing its helpers.

use axum::http::StatusCode;
use sp_core::presentation_trim::{Part, Trim};

use super::{json, one_item, send};
use crate::api::routes::tests::{test_state, test_state_with_engine_rx};
use crate::presentation::store;
use crate::{AppState, EngineCommand};

fn t(start_ms: Option<u64>, end_ms: Option<u64>) -> Trim {
    Trim { start_ms, end_ms }
}

async fn length(state: &AppState, video: i64, ms: i64) {
    sqlx::query("UPDATE videos SET duration_ms = ? WHERE id = ?")
        .bind(ms)
        .bind(video)
        .execute(&state.pool)
        .await
        .unwrap();
}

async fn put(state: &AppState, id: i64, item: i64, body: &str) -> (StatusCode, String) {
    let uri = format!("/api/v1/presentations/{id}/items/{item}/trim");
    send(state, "PUT", &uri, body.as_bytes().to_vec()).await
}

#[tokio::test]
async fn an_items_points_are_set_listed_changed_and_cleared() {
    let state = test_state().await;
    let (id, item, video) = one_item(&state, "video", true).await;
    length(&state, video, 60_000).await;
    let listed = || async {
        let uri = format!("/api/v1/presentations/{id}");
        let one = json(&state, "GET", &uri, "").await.1["items"][0].clone();
        (one["start_ms"].clone(), one["end_ms"].clone())
    };
    let null = serde_json::Value::Null;
    assert_eq!(listed().await, (null.clone(), null.clone()), "as made");
    for (body, start, end) in [
        (
            r#"{"start_ms":5000,"end_ms":50000}"#,
            5000.into(),
            50000.into(),
        ),
        (r#"{"end_ms":40000}"#, null.clone(), 40000.into()),
        (
            r#"{"start_ms":0,"end_ms":60000}"#,
            null.clone(),
            null.clone(),
        ),
        (r#"{"start_ms":7}"#, 7.into(), null.clone()),
        ("{}", null.clone(), null.clone()),
    ] {
        assert_eq!(put(&state, id, item, body).await.0, StatusCode::NO_CONTENT);
        assert_eq!(listed().await, (start, end), "{body}");
    }
}

#[tokio::test]
async fn points_that_cannot_play_are_refused_and_nothing_is_stored() {
    let state = test_state().await;
    let (id, item, video) = one_item(&state, "audio", true).await;
    let start = r#"{"start_ms":5000}"#;
    let (status, why) = put(&state, id, item, start).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(why, "the item's length is not known yet");
    length(&state, video, 60_000).await;
    for (body, why) in [
        (
            r#"{"start_ms":9,"end_ms":9}"#,
            "the start must be before the end",
        ),
        (r#"{"end_ms":60001}"#, "a point lies outside the item"),
        (r#"{"start_ms":-1}"#, "body: invalid value"),
        (r#"{"start":1}"#, "body: unknown field"),
    ] {
        let (status, text) = put(&state, id, item, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(text.starts_with(why), "{body}: {text}");
    }
    assert_eq!(put(&state, id, item + 1, start).await.0, 404);
    assert_eq!(put(&state, id + 1, item, start).await.0, 404);
    assert!(
        store::items(&state.pool, id).await.unwrap()[0]
            .trim
            .is_whole()
    );

    let (id, picture, video) = one_item(&state, "image", true).await;
    length(&state, video, 7_200_000).await;
    let (status, why) = put(&state, id, picture, start).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(why, "a picture has no start or end");
}

/// One file twice is one video and two items: the tap names its item, and
/// the engine gets that item's points. A page that names none gets the first
/// tile's; an item that is not this video's is refused.
#[tokio::test]
async fn a_tap_plays_its_own_items_points() {
    let (state, mut engine) = test_state_with_engine_rx().await;
    let (id, first, video) = one_item(&state, "video", true).await;
    let second = store::add_item(&state.pool, id, video, "video", "t2", "f", 2)
        .await
        .unwrap();
    for (item, points) in [
        (first, t(Some(1_000), Some(2_000))),
        (second, t(None, Some(9_000))),
    ] {
        assert!(
            store::set_trim(&state.pool, id, item, points)
                .await
                .unwrap()
        );
    }
    while engine.try_recv().is_ok() {} // the presentation's own pipeline
    let uri = format!("/api/v1/playlists/{id}/play-video");
    let body = |item: &str| format!(r#"{{"video_id":{video}{item}}}"#).into_bytes();
    assert!(
        store::set_fade(&state.pool, id, second, 2_500)
            .await
            .unwrap()
    );
    for (item, want, fade_ms, named) in [
        (
            format!(r#","item_id":{first}"#),
            t(Some(1_000), Some(2_000)),
            1_000,
            first,
        ),
        (
            format!(r#","item_id":{second}"#),
            t(None, Some(9_000)),
            2_500,
            second,
        ),
        (String::new(), t(Some(1_000), Some(2_000)), 1_000, first),
    ] {
        let (status, _) = send(&state, "POST", &uri, body(&item)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        match engine.try_recv() {
            Ok(EngineCommand::PlayVideo {
                playlist_id,
                video_id,
                position_ms: None,
                part,
            }) => {
                // #392: a tap crossfades by the presentation's fade (the
                // stored default, 1 s) with the slideshow off too.
                let want = Part {
                    trim: want,
                    fade_ms,
                    still: false,
                    item: Some(named),
                    xfade_ms: 1_000,
                    hold_end: false,
                    // #392 gap 3: the whole picture unless chosen.
                    place: sp_core::fit::Place::Fit,
                };
                assert_eq!((playlist_id, video_id, part), (id, video, want), "{item}");
            }
            other => panic!("expected PlayVideo, got {other:?}"),
        }
    }
    let wrong = format!(r#","item_id":{}"#, second + 1);
    let (status, _) = send(&state, "POST", &uri, body(&wrong)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(engine.try_recv().is_err(), "nothing plays");
}

/// Every other playlist reads no points, whatever the body names.
#[tokio::test]
async fn a_song_is_played_whole() {
    let (state, mut engine) = test_state_with_engine_rx().await;
    for sql in [
        "INSERT INTO playlists (id, name, youtube_url) VALUES (500, 'ytfast', 'u')",
        "INSERT INTO videos (id, playlist_id, youtube_id, normalized) VALUES (501, 500, 'a', 1)",
    ] {
        sqlx::query(sql).execute(&state.pool).await.unwrap();
    }
    let body = br#"{"video_id":501,"item_id":1}"#.to_vec();
    let uri = "/api/v1/playlists/500/play-video";
    assert_eq!(send(&state, "POST", uri, body).await.0, 204);
    match engine.try_recv() {
        Ok(EngineCommand::PlayVideo { part, .. }) => assert_eq!(part, Part::default()),
        other => panic!("expected PlayVideo, got {other:?}"),
    }
}

/// 1 s unless set, 0 = none, 10 s at most; a picture has none, and its tap
/// plays none.
#[tokio::test]
async fn an_items_fade_is_set_and_a_picture_has_none() {
    let (state, mut engine) = test_state_with_engine_rx().await;
    let (id, item, _) = one_item(&state, "audio", true).await;
    let fade = |item: i64| format!("/api/v1/presentations/{id}/items/{item}/fade");
    let listed = || async { store::items(&state.pool, id).await.unwrap()[0].fade_ms };
    assert_eq!(listed().await, 1_000);
    for ms in [0, 10_000, 500] {
        let body = format!(r#"{{"fade_ms":{ms}}}"#).into_bytes();
        assert_eq!(send(&state, "PUT", &fade(item), body).await.0, 204);
        assert_eq!(listed().await, ms);
    }
    for body in [r#"{"fade_ms":10001}"#, r#"{"fade_ms":-1}"#, "{}"] {
        let body = body.as_bytes().to_vec();
        assert_eq!(send(&state, "PUT", &fade(item), body).await.0, 400);
    }
    let one = br#"{"fade_ms":1}"#.to_vec();
    assert_eq!(
        send(&state, "PUT", &fade(item + 1), one.clone()).await.0,
        404
    );
    assert_eq!(listed().await, 500, "a refusal stores nothing");

    let (id, picture, video) = one_item(&state, "image", true).await;
    let uri = format!("/api/v1/presentations/{id}/items/{picture}/fade");
    assert_eq!(send(&state, "PUT", &uri, one).await.0, 400);
    while engine.try_recv().is_ok() {} // the presentations' own pipelines
    let body = format!(r#"{{"video_id":{video},"item_id":{picture}}}"#);
    let uri = format!("/api/v1/playlists/{id}/play-video");
    assert_eq!(send(&state, "POST", &uri, body.into_bytes()).await.0, 204);
    match engine.try_recv() {
        // #378: a photo stands 2 h (the slideshow off): no fade, no points
        // of its own; #392: it crossfades in by the presentation's fade.
        Ok(EngineCommand::PlayVideo { part, .. }) => assert_eq!(
            part,
            Part {
                trim: t(None, Some(7_200_000)),
                fade_ms: 0,
                still: true,
                item: Some(picture),
                xfade_ms: 1_000,
                hold_end: false,
                // #388: placed whole on every target.
                place: sp_core::fit::Place::Fit,
            }
        ),
        other => panic!("expected PlayVideo, got {other:?}"),
    }
}
