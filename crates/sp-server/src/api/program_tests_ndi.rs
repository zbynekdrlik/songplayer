//! #279 P1b: `GET /api/v1/program` and the cut answer carry `ndi`, NDI
//! `SP-program`'s source and its delay line (`playback::ndi_feed`), next to
//! the other blocks. Through the real axum router.
//! Wired via `#[cfg(test)] #[path = "program_tests_ndi.rs"] mod tests_ndi;`.

use axum::http::StatusCode;
use sp_core::config::NdiSource;
use sp_core::genlock::{GENLOCK_GRID_FPS, floor_boundary_100ns, strict_next_boundary_100ns};

use super::tests::{add_playlist, call};
use crate::api::routes::tests::test_state;
use crate::playback::frame_buf::SharedFrame;

/// #305 item 3: `ndi.discoverable` before the check began.
fn starting() -> serde_json::Value {
    serde_json::json!({
        "state": "starting",
        "since_ms": null,
        "seen_at_ms": null,
        "read_at_ms": null,
        "address": null,
        "on_dante": false,
        "reads": 0,
        "misses": 0,
        "expected": null,
        "reason": null,
    })
}

#[tokio::test]
async fn get_program_reports_the_ndi_block() {
    let state = test_state().await;
    let (status, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json["ndi"],
        serde_json::json!({
            "setting": "cpu",
            "source": "cpu",
            "delay_slots": 0,
            "fourcc": "UYVA",
            "repeats": 0,
            "readback_late": 0,
            "readback_late_events": [],
            "feed_coalesced": 0,
            "switches": 0,
            "readback_us_p99": 0,
            "uyvy_us_p99": 0,
            "discoverable": starting(),
            "runtime": null,
            "gain_db": 0.0,
            "gain_limited_frames": 0,
        }),
        "the default: the CPU canvas, nothing read back"
    );

    // The GPU readback, as the threads report it: a switch and a repeat,
    // a readback with its pass, a picture past the depth and a late one.
    let max = state.program_bus.max().clone();
    max.set_ndi_source(NdiSource::Gpu);
    max.ndi.record_boundary(NdiSource::Gpu, true, true);
    max.ndi.record_readback(1_700, Some(450));
    for k in 1..=4 {
        max.ndi.push(k, SharedFrame::new(vec![0; 4]));
    }
    assert!(
        max.ndi.take_at(4, 10_000).is_some(),
        "boundary 4 sent: 2 and 3 go with it"
    );
    max.ndi.push_at(3, SharedFrame::new(vec![0; 4]), 10_250);
    let pid = add_playlist(&state.pool, "slow").await;
    let (status, json) = call(
        state,
        "POST",
        "/api/v1/program/cut",
        Some(serde_json::json!({ "source": pid })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json["ndi"],
        serde_json::json!({
            "setting": "gpu",
            "source": "gpu",
            "delay_slots": 1,
            "fourcc": "UYVA",
            "repeats": 1,
            "readback_late": 1,
            "readback_late_events": [{ "utc_ms": 0, "behind_slots": 0, "late_us": 250 }],
            "feed_coalesced": 1,
            "switches": 1,
            "readback_us_p99": 1700,
            "uyvy_us_p99": 450,
            "discoverable": starting(),
            "runtime": null,
            "gain_db": 0.0,
            "gain_limited_frames": 0,
        }),
        "the cut answer carries it too"
    );
}

/// #305 item 3: `ndi.discoverable` as the check reads it, and its
/// `degraded_reason` "SP-program not discoverable on the network" once it is
/// lost past the grace; the receiver reason keeps precedence, and a listing
/// again clears it.
#[tokio::test]
async fn get_program_reports_sp_program_s_discoverability() {
    use crate::playback::ndi_discover::At;
    use sp_ndi::FoundSource;
    use sp_ndi::test_util::MockNdiSourceFinder;
    let state = test_state().await;
    let discover = state.program_bus.max().ndi.discover.clone();
    let finder = MockNdiSourceFinder::default();
    // The route judges staleness on the real monotonic clock: the reads are
    // placed up to now (UTC values of the test's own).
    let mono = At::now().mono_ms;
    let at = |t: i64| At {
        mono_ms: mono - 41_000 + t,
        utc_ms: t,
    };
    discover.begin("RESOLUME-PP (SP-program)".into(), at(1_000));
    for t in [11_000, 21_000, 31_000] {
        discover.poll(&finder, &[], || at(t));
    }
    let (status, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["ndi"]["discoverable"]["state"], "not_discoverable");
    assert_eq!(json["ndi"]["discoverable"]["since_ms"], 31_000);
    assert_eq!(json["ndi"]["discoverable"]["misses"], 3);
    assert_eq!(
        json["degraded_reason"], "SP-program not discoverable on the network",
        "nothing on program: the source still must be findable"
    );

    // A source on program with no receiver: the receiver reason first.
    let pid = add_playlist(&state.pool, "slow").await;
    state.program_bus.select_initial(pid, None);
    state.program_bus.set_connections(0);
    let (_, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(json["degraded_reason"], "no NDI receiver on SP-program");

    state.program_bus.set_connections(1);
    finder.set_sources(vec![FoundSource {
        name: "resolume-pp (SP-program)".into(),
        url: "10.77.8.201:5961".into(),
    }]);
    discover.poll(&finder, &[], || at(41_000));
    let (_, json) = call(state, "GET", "/api/v1/program", None).await;
    assert_eq!(json["degraded_reason"], serde_json::Value::Null);
    assert_eq!(
        json["ndi"]["discoverable"],
        serde_json::json!({
            "state": "discoverable",
            "since_ms": 41_000,
            "seen_at_ms": 41_000,
            "read_at_ms": 41_000,
            "address": "10.77.8.201:5961",
            "on_dante": false,
            "reads": 4,
            "misses": 0,
            "expected": "RESOLUME-PP (SP-program)",
            "reason": null,
        })
    );
}

/// #357: a listing of `SP-program` at a Dante address is the fault
/// `on_dante_network` on the route, with its own `degraded_reason` (whatever
/// is on program, after the receiver reason); a LAN listing clears it.
#[tokio::test]
async fn get_program_names_a_dante_listing_as_a_fault() {
    use crate::dante_guard::Cidr;
    use crate::playback::ndi_discover::At;
    use sp_ndi::FoundSource;
    use sp_ndi::test_util::MockNdiSourceFinder;
    let state = test_state().await;
    let discover = state.program_bus.max().ndi.discover.clone();
    let finder = MockNdiSourceFinder::default();
    let dante = [Cidr::parse("10.77.7.0/24").unwrap()];
    let mono = At::now().mono_ms;
    let at = |t: i64| At {
        mono_ms: mono - 21_000 + t,
        utc_ms: t,
    };
    discover.begin("RESOLUME-SNV (SP-program)".into(), at(1_000));
    let listed = |url: &str| {
        vec![FoundSource {
            name: "RESOLUME-SNV (SP-program)".into(),
            url: url.into(),
        }]
    };
    finder.set_sources(listed("10.77.7.107:5961"));
    discover.poll(&finder, &dante, || at(11_000));
    let (status, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["ndi"]["discoverable"]["state"], "on_dante_network");
    assert_eq!(json["ndi"]["discoverable"]["on_dante"], true);
    assert_eq!(json["ndi"]["discoverable"]["address"], "10.77.7.107:5961");
    assert_eq!(json["ndi"]["discoverable"]["since_ms"], 11_000);
    assert_eq!(
        json["degraded_reason"], "SP-program listed on the Dante network",
        "nothing on program: NDI must never appear on the Dante network"
    );

    // A source on program with no receiver: the receiver reason first.
    let pid = add_playlist(&state.pool, "slow").await;
    state.program_bus.select_initial(pid, None);
    state.program_bus.set_connections(0);
    let (_, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(json["degraded_reason"], "no NDI receiver on SP-program");
    state.program_bus.set_connections(2);
    let (_, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(
        json["degraded_reason"], "SP-program listed on the Dante network",
        "a receiver never hides it"
    );

    finder.set_sources(listed("10.77.9.201:5961"));
    discover.poll(&finder, &dante, || at(21_000));
    let (_, json) = call(state, "GET", "/api/v1/program", None).await;
    assert_eq!(json["degraded_reason"], serde_json::Value::Null);
    assert_eq!(json["ndi"]["discoverable"]["state"], "discoverable");
    assert_eq!(json["ndi"]["discoverable"]["on_dante"], false);
    assert_eq!(json["ndi"]["discoverable"]["since_ms"], 21_000);
}

/// #407: the alpha switch through the real router: ON at the start with
/// `ndi.fourcc` UYVA, OFF names UYVY on the wire and in the answer, and
/// back. The sender reads the same switch (`bus.item()`).
#[tokio::test]
async fn the_ndi_alpha_route_switches_the_fourcc_on_the_wire() {
    let state = test_state().await;
    let (_, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(json["ndi_alpha"], serde_json::json!(true), "{json}");
    assert_eq!(json["ndi"]["fourcc"], "UYVA");

    let off = Some(serde_json::json!({ "on": false }));
    let (status, json) = call(state.clone(), "POST", "/api/v1/program/ndi-alpha", off).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json, serde_json::json!({ "ndi_alpha": false }));
    assert!(!state.program_bus.item().ndi_alpha(), "the sender's switch");
    assert!(!state.program_bus.item().burn_on(), "the burn is its own");
    let (_, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
    assert_eq!(json["ndi_alpha"], serde_json::json!(false));
    assert_eq!(json["ndi"]["fourcc"], "UYVY");

    let on = Some(serde_json::json!({ "on": true }));
    let (status, json) = call(state.clone(), "POST", "/api/v1/program/ndi-alpha", on).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json, serde_json::json!({ "ndi_alpha": true }));
    let (_, json) = call(state, "GET", "/api/v1/program", None).await;
    assert_eq!(json["ndi"]["fourcc"], "UYVA");
}

/// #407: a body without its switch is refused, and the alpha stays on.
#[tokio::test]
async fn an_ndi_alpha_request_without_its_switch_is_refused() {
    let state = test_state().await;
    let body = Some(serde_json::json!({ "alpha": false }));
    let (status, _) = call(state.clone(), "POST", "/api/v1/program/ndi-alpha", body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(state.program_bus.item().ndi_alpha());
}

/// #279 P5: NDI `SP-program` has no second source: when no picture comes back
/// from the graphics card for more than `NDI_FEED_STALE_SLOTS` boundaries the
/// receivers see a standing picture, and `degraded_reason` says so (also on
/// the rig-service status, in Slovak); the next one that comes back clears it.
#[tokio::test]
async fn get_program_names_a_picture_that_no_longer_comes_back_from_the_card() {
    const REASON: &str = "SP-program's picture does not come back from the graphics card";
    let state = test_state().await;
    let max = state.program_bus.max().clone();
    let backend = std::sync::Arc::new(sp_ndi::test_util::MockNdiBackend::new());
    let sender = sp_ndi::NdiSender::new_with_clocking(backend, "SP-program", false, false)
        .expect("mock sender");
    let mut out =
        crate::playback::program_output::ProgramOutput::new(sender, 4, 2).with_max(max.clone());
    let boundaries: Vec<i64> = std::iter::successors(
        Some(floor_boundary_100ns(
            17_900_000_000_000_000,
            GENLOCK_GRID_FPS,
        )),
        |&b| Some(strict_next_boundary_100ns(b, GENLOCK_GRID_FPS)),
    )
    .take(33)
    .collect();
    let at = |k: usize| boundaries[k];
    let whole = || SharedFrame::new(vec![7; 24]);
    let reason = || async {
        let (_, json) = call(state.clone(), "GET", "/api/v1/program", None).await;
        json["degraded_reason"].clone()
    };
    let mut serve = |k: usize| {
        out.submit(crate::playback::program_bus::ProgramJob::Standby { stamp_100ns: at(k) })
    };

    max.ndi.push(at(0), whole());
    (0..=30).for_each(|k| {
        serve(k);
    });
    assert_eq!(reason().await, serde_json::Value::Null, "30 behind: fresh");
    serve(31);
    assert_eq!(reason().await, REASON, "31 behind: it stands");
    assert_eq!(
        crate::rig::status::degraded_sk(REASON),
        "Obraz NDI SP-program stojí: z grafickej karty sa nevracia"
    );

    max.ndi.push(at(32), whole());
    serve(32);
    assert_eq!(reason().await, serde_json::Value::Null, "it came back");
}
