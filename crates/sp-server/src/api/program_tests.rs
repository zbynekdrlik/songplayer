//! #209 `GET /api/v1/program` + `POST /api/v1/program/cut`, through the real
//! axum router. Shares `test_state`/`app` with `routes_tests.rs`.
//! Wired via `#[cfg(test)] #[path = "program_tests.rs"] mod tests;`.

use crate::api::routes::tests::{app, test_state};
use crate::playback::program_bus::{
    PROGRAM_NDI_NAME, ProgramBus, SETTING_PROGRAM_SOURCE, restore_selected_source,
};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

pub(super) async fn add_playlist(pool: &sqlx::SqlitePool, name: &str) -> i64 {
    sqlx::query("INSERT INTO playlists (name, youtube_url, ndi_output_name) VALUES (?, ?, ?)")
        .bind(name)
        .bind(format!("https://youtube.com/playlist?list={name}"))
        .bind(format!("SP-{name}"))
        .execute(pool)
        .await
        .unwrap()
        .last_insert_rowid()
}

pub(super) async fn call(
    state: crate::AppState,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut req = Request::builder().method(method).uri(uri);
    let body = match body {
        Some(v) => {
            req = req.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = app(state).oneshot(req.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

#[tokio::test]
async fn get_program_reports_no_source_before_any_cut() {
    let state = test_state().await;
    let (status, json) = call(state, "GET", "/api/v1/program", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["ndi_name"], PROGRAM_NDI_NAME);
    assert!(json["source"].is_null());
    assert!(json["previous"].is_null());
    assert!(json["cut_boundary_100ns"].is_null());
    assert_eq!(json["health"]["forwarded"], 0);
    assert_eq!(json["health"]["filled"], 0);
    assert_eq!(json["health"]["cuts"], 0);
}

/// #221: the program answer has no `follow` block (L5 deleted the OBS
/// follow) and no `legacy_cg` record (B4 step 6), and its receiver
/// expectation is SP-program's own: while a source is on program, no NDI
/// receiver on `SP-program` is the `degraded_reason`; nothing on program, a
/// receiver connected, or no receiver poll yet (the count's 0 is no
/// reading, review round 1) is none.
#[tokio::test]
async fn the_program_answer_has_no_follow_no_legacy_cg_and_expects_sp_program_s_receiver() {
    let state = test_state().await;
    let (_, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert!(json.get("follow").is_none(), "{json}");
    assert!(json.get("legacy_cg").is_none(), "{json}");
    assert_eq!(
        json["degraded_reason"],
        serde_json::Value::Null,
        "nothing on program"
    );

    let slow = add_playlist(&state.pool, "slow").await;
    state.program_bus.select_initial(slow, Some("sp-slow"));
    let (_, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(json["health"]["connections"], 0);
    assert_eq!(
        json["degraded_reason"],
        serde_json::Value::Null,
        "the sender has not polled its receivers yet"
    );

    state.program_bus.set_connections(0);
    let (_, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(json["degraded_reason"], "no NDI receiver on SP-program");

    state.program_bus.set_connections(2);
    let (_, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(json["degraded_reason"], serde_json::Value::Null);

    // The screen share on program expects a receiver on SP-program the same way.
    state.program_bus.set_connections(0);
    state.program_bus.select_initial(-3, None);
    let (_, json) = call(state, "GET", "/api/v1/program", None).await;
    assert_eq!(json["degraded_reason"], "no NDI receiver on SP-program");
}

#[tokio::test]
async fn cut_selects_the_source_get_reports_it_and_it_persists() {
    let state = test_state().await;
    let slow = add_playlist(&state.pool, "slow").await;
    let fast = add_playlist(&state.pool, "fast").await;

    let (status, json) = call(
        state.clone(),
        "POST",
        "/api/v1/program/cut",
        Some(serde_json::json!({ "source": slow })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["source"], slow);
    assert!(json["cut_boundary_100ns"].as_i64().is_some_and(|b| b > 0));
    assert_eq!(json["health"]["cuts"], 1);

    let (status, json) = call(
        state.clone(),
        "POST",
        "/api/v1/program/cut",
        Some(serde_json::json!({ "source": fast })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["source"], fast);
    assert_eq!(json["health"]["cuts"], 2);

    let (status, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["source"], fast);
    assert_eq!(json["health"]["cuts"], 2);
    assert_eq!(state.program_bus.status().source, Some(fast));

    // Persisted: a restart restores the selected source.
    let stored = crate::db::models::get_setting(&state.pool, SETTING_PROGRAM_SOURCE)
        .await
        .unwrap();
    assert_eq!(stored, Some(fast.to_string()));
    let restarted = ProgramBus::new();
    assert_eq!(
        restore_selected_source(&state.pool, &restarted).await,
        Some(fast)
    );
    assert_eq!(restarted.status().source, Some(fast));
}

#[tokio::test]
async fn a_cut_away_from_a_restored_source_reports_it_as_previous() {
    let state = test_state().await;
    let slow = add_playlist(&state.pool, "slow").await;
    let fast = add_playlist(&state.pool, "fast").await;
    state.program_bus.select_initial(slow, None); // as restored at startup
    let (status, json) = call(
        state.clone(),
        "POST",
        "/api/v1/program/cut",
        Some(serde_json::json!({ "source": fast })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["source"], fast);
    assert_eq!(
        json["previous"], slow,
        "slow owns every boundary before the cut"
    );
    let (_, json) = call(state, "GET", "/api/v1/program", None).await;
    assert_eq!(json["previous"], slow);
}

#[tokio::test]
async fn cut_to_an_unknown_playlist_is_404_and_changes_nothing() {
    let state = test_state().await;
    let (status, _) = call(
        state.clone(),
        "POST",
        "/api/v1/program/cut",
        Some(serde_json::json!({ "source": 4242 })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(state.program_bus.status().source, None);
    assert_eq!(
        crate::db::models::get_setting(&state.pool, SETTING_PROGRAM_SOURCE)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn cut_without_a_source_is_rejected() {
    let state = test_state().await;
    let (status, _) = call(
        state.clone(),
        "POST",
        "/api/v1/program/cut",
        Some(serde_json::json!({ "src": 1 })),
    )
    .await;
    assert!(status.is_client_error(), "got {status}");
    assert_eq!(state.program_bus.status().health.cuts, 0);
}

/// #415: -1 was a program source of its own once; it is unknown like any
/// other id that names none, and nothing of it is left on the answer.
#[tokio::test]
async fn cut_to_minus_one_is_404_and_changes_nothing() {
    let state = test_state().await;
    let slow = add_playlist(&state.pool, "slow").await;
    state.program_bus.select_initial(slow, None);
    let cut = Some(serde_json::json!({ "source": -1 }));
    let (status, _) = call(state.clone(), "POST", "/api/v1/program/cut", cut).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(state.program_bus.status().source, Some(slow));
    assert_eq!(
        crate::db::models::get_setting(&state.pool, SETTING_PROGRAM_SOURCE)
            .await
            .unwrap(),
        None
    );
    let (_, json) = call(state, "GET", "/api/v1/program", None).await;
    assert!(json.get("input").is_none(), "{json}");
}

#[tokio::test]
async fn a_persisted_playlist_is_restored() {
    let state = test_state().await;
    crate::db::models::set_setting(&state.pool, SETTING_PROGRAM_SOURCE, "5")
        .await
        .unwrap();
    let bus = ProgramBus::new();
    assert_eq!(restore_selected_source(&state.pool, &bus).await, Some(5));
    assert_eq!(bus.status().source, Some(5));
}

// ---- #215: the `transition` block -----------------------------------------

#[tokio::test]
async fn the_program_reports_the_transition() {
    use crate::playback::program_transition::{SpecSource, TransitionSpec};
    let state = test_state().await;
    let (status, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json["transition"],
        serde_json::json!({
            "kind": "cut",
            "duration_ms": 0,
            "n_slots": 0,
            "source": "fallback",
            "active": null,
            "transitions_done": 0,
            "mixed_boundaries": 0,
            "side_fills": 0,
            "cue_wait_boundaries": 0,
            "cue_timeouts": 0,
        }),
        "until the transition-settings task sets one, a cut is a hard cut"
    );

    // A cut with a 300 ms fade in force opens a 9-slot window from the
    // program's source to the new one.
    let slow = add_playlist(&state.pool, "slow").await;
    let fast = add_playlist(&state.pool, "fast").await;
    state.program_bus.select_initial(slow, None);
    assert!(
        state
            .program_bus
            .set_transition(TransitionSpec::fade(300, SpecSource::Setting))
    );
    let (status, json) = call(
        state.clone(),
        "POST",
        "/api/v1/program/cut",
        Some(serde_json::json!({ "source": fast })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let start = json["cut_boundary_100ns"].as_i64().expect("a cut boundary");
    assert_eq!(
        json["transition"],
        serde_json::json!({
            "kind": "fade",
            "duration_ms": 300,
            "n_slots": 9,
            "source": "setting",
            "active": {
                "from": slow,
                "to": fast,
                "start_boundary_100ns": start,
                "n_slots": 9,
                "served_slots": 0,
                "progress": 0,
            },
            "transitions_done": 0,
            "mixed_boundaries": 0,
            "side_fills": 0,
            "cue_wait_boundaries": 0,
            "cue_timeouts": 0,
        })
    );
    let (_, json) = call(state, "GET", "/api/v1/program", None).await;
    assert_eq!(json["transition"]["active"]["to"], fast);
}

// ---- #221: the on-air publication -------------------------------------------

#[tokio::test]
async fn a_dashboard_cut_is_published_with_the_playlists_catalog_scene() {
    let state = test_state().await;
    let fast = add_playlist(&state.pool, "fast").await; // ndi_output_name SP-fast
    let (status, _) = call(
        state.clone(),
        "POST",
        "/api/v1/program/cut",
        Some(serde_json::json!({ "source": fast })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let on_air = state.program_bus.on_air_now();
    assert_eq!(
        (on_air.seq, on_air.source, on_air.scene.as_deref()),
        (1, Some(fast), Some("sp-fast"))
    );
}

/// #221 L3: `/api/v1/status.active_scene` is SP-program's scene from the one
/// resolver after a cut (#410: the post-deploy suites and the scene
/// vocabulary of `e2e/program-cut.ts` read it; the facade that answered
/// `GetCurrentProgramScene` with it is deleted).
#[tokio::test]
async fn the_status_names_sp_programs_scene_after_a_cut() {
    let state = test_state().await;
    let fast = add_playlist(&state.pool, "fast").await; // ndi_output_name SP-fast
    let (_, json) = call(state.clone(), "GET", "/api/v1/status", None).await;
    assert_eq!(json["active_scene"], serde_json::Value::Null);
    let (status, _) = call(
        state.clone(),
        "POST",
        "/api/v1/program/cut",
        Some(serde_json::json!({ "source": fast })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, json) = call(state.clone(), "GET", "/api/v1/status", None).await;
    assert_eq!(json["active_scene"], "sp-fast");
}

/// #210: `health.timing` carries the `SP-program` sender's per-boundary
/// stage timing, under these names, so the box can read which stage made a
/// VBAN hand-off late.
#[tokio::test]
async fn get_program_reports_the_senders_boundary_timing() {
    let state = test_state().await;
    let b = 17_907_771_311_333_333;
    let late =
        state
            .program_bus
            .record_timing(&crate::playback::program_output_timing::BoundaryMarks {
                stamp_100ns: b,
                taken_100ns: b + 60_000,
                fed_100ns: b + 700_000,
                submit_start_100ns: b + 700_000,
                submitted_100ns: b + 770_000,
            });
    assert!(
        late.is_some(),
        "70 ms late: after its first packet was due (L = 66.7 ms), WARNed"
    );
    let (status, json) = call(state, "GET", "/api/v1/program", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json["health"]["timing"],
        serde_json::json!({
            "boundaries": 1,
            "ready_late_us_max": 6000,
            "vban_feed_late_us_max": 70000,
            "submit_us_max": 7000,
            "ready_late_over_5ms": 1,
            "vban_feed_late_over_5ms": 1,
            "submit_over_5ms": 1,
            "vban_feed_late_over_10ms": 1,
            "vban_feed_late_over_budget": 1,
            "warned": 1
        })
    );
}
