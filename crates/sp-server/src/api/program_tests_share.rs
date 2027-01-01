//! #360: the screen share as program source `-3` on `GET /api/v1/program`
//! (`share`) and `POST /api/v1/program/cut`, through the real router; its
//! name on the on-air resolver, its absence from the wall owners and from a
//! restored selection. Wired via `#[cfg(test)] #[path =
//! "program_tests_share.rs"] mod tests_share;` in `api/program.rs`.

use axum::http::StatusCode;
use serde_json::json;
use sp_core::config::{PROGRAM_SHARE_ID, PROGRAM_SHARE_LABEL};
use sp_core::screen_share::{AudioHello, Hello, VideoHello};

use super::tests::{add_playlist, call};
use crate::api::routes::tests::test_state;
use crate::playback::program_bus::{ProgramBus, SETTING_PROGRAM_SOURCE, restore_selected_source};
use crate::playback::program_on_air::{OnAir, program_scene_name, wall_owner};

pub(super) fn hello() -> Hello {
    Hello {
        kind: "hello".into(),
        name: "Chrome macOS".into(),
        video: VideoHello {
            codec: "avc1.42E028".into(),
            width: 1920,
            height: 1080,
        },
        audio: Some(AudioHello {
            rate: 48_000,
            channels: 2,
        }),
    }
}

#[tokio::test]
async fn the_program_answer_carries_the_share() {
    let state = test_state().await;
    let (_, idle) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(idle["share"]["id"], json!(-3));
    assert_eq!(idle["share"]["label"], json!("Zdieľanie NB"));
    assert_eq!(idle["share"]["state"], json!("idle"));
    assert_eq!(idle["share"]["connected"], json!(false));
    state.program_bus.share().claim(&hello()).unwrap();
    let (_, on) = call(state, "GET", "/api/v1/program", None).await;
    assert_eq!(on["share"]["connected"], json!(true));
    assert_eq!(on["share"]["sharer"], json!("Chrome macOS"));
    assert_eq!(on["share"]["has_audio"], json!(true));
    assert_eq!(
        on["share"]["state"],
        json!("idle"),
        "the input thread reports buffering"
    );
}

#[tokio::test]
async fn a_cut_to_the_share_is_404_while_nobody_shares() {
    let state = test_state().await;
    let cut = Some(json!({ "source": PROGRAM_SHARE_ID }));
    let (status, _) = call(state.clone(), "POST", "/api/v1/program/cut", cut).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(state.program_bus.status().source, None);
}

#[tokio::test]
async fn a_cut_to_a_connected_share_selects_it_and_names_it() {
    let state = test_state().await;
    let slow = add_playlist(&state.pool, "slow").await;
    state.program_bus.select_initial(slow, None);
    state.program_bus.share().claim(&hello()).unwrap();
    let cut = Some(json!({ "source": PROGRAM_SHARE_ID }));
    let (status, json) = call(state.clone(), "POST", "/api/v1/program/cut", cut).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["source"], json!(-3));
    assert_eq!(json["previous"], json!(slow));
    let (_, status) = call(state.clone(), "GET", "/api/v1/status", None).await;
    assert_eq!(status["active_scene"], json!(PROGRAM_SHARE_LABEL));
    let on_air = state.program_bus.on_air_now();
    assert_eq!(on_air.source, Some(PROGRAM_SHARE_ID));
    assert_eq!(wall_owner(&on_air), None, "the share owns no wall output");
    assert_eq!(
        crate::db::models::get_setting(&state.pool, SETTING_PROGRAM_SOURCE)
            .await
            .unwrap()
            .as_deref(),
        Some("-3")
    );
}

#[test]
fn the_resolver_names_the_share_and_it_is_no_wall_owner() {
    let on = OnAir {
        seq: 1,
        source: Some(PROGRAM_SHARE_ID),
        ..OnAir::default()
    };
    assert_eq!(program_scene_name(&on).as_deref(), Some("Zdieľanie NB"));
    assert_eq!(wall_owner(&on), None);
    let playlist = OnAir {
        source: Some(4),
        ..on
    };
    assert_eq!(wall_owner(&playlist), Some(4));
}

#[tokio::test]
async fn a_persisted_share_is_never_restored() {
    let state = test_state().await;
    crate::db::models::set_setting(&state.pool, SETTING_PROGRAM_SOURCE, "-3")
        .await
        .unwrap();
    let bus = ProgramBus::new();
    assert_eq!(restore_selected_source(&state.pool, &bus).await, None);
    assert_eq!(bus.status().source, None);
}
