//! The decode cap (#282, `max_resolution`): its resolution and application,
//! and the `video_decode` status block. Wired via
//! `#[cfg(test)] #[path = "video_decode_tests.rs"] mod tests;`.
//!
//! Only `the_startup_applies_the_stored_cap_to_the_process_value` touches
//! the process value ([`global`]); every other test has its own.

use std::sync::Arc;
use std::time::{Duration, Instant};

use sp_decoder::{DetachedCounts, HwDecodeStats};
use tokio::sync::broadcast;

use super::{
    DecodeCap, VIDEO_DECODE_SETTINGS_POLL, VideoDecodeStatus, apply_setting, global,
    load_max_height, run_settings_task, start, status, status_of,
};
use crate::db::models::set_setting;
use crate::playback::gpu_resident::{PipelineDecode, RingStatus};

async fn settings_pool() -> sqlx::SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    pool
}

/// Poll `done` on the runtime until it holds (bounded: 20 s).
async fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[test]
fn set_max_height_says_whether_the_cap_changed() {
    let cap = DecodeCap::default();
    assert_eq!(cap.max_height(), 2160, "automatic");
    assert!(cap.set_max_height(1080), "2160 → 1080 is a change");
    assert_eq!(cap.max_height(), 1080);
    assert!(!cap.set_max_height(1080), "1080 → 1080 is not");
    assert!(cap.set_max_height(2160));
    assert_eq!(cap.max_height(), 2160);
}

/// #282: the decode cap is `max_resolution` through the download's own
/// rule: automatic = 2160; a number clamped to 480..=2160.
#[tokio::test]
async fn the_decode_cap_follows_max_resolution() {
    let pool = settings_pool().await;
    assert_eq!(load_max_height(&pool).await.unwrap(), 2160);
    for (stored, rows) in [("1080", 1080), (" 720 ", 720), ("100", 480), ("", 2160)] {
        set_setting(&pool, "max_resolution", stored).await.unwrap();
        assert_eq!(load_max_height(&pool).await.unwrap(), rows, "{stored:?}");
    }
}

#[tokio::test]
async fn apply_sets_the_cap_the_producer_reads_and_says_what_changed() {
    let pool = settings_pool().await;
    let cap = DecodeCap::default();
    assert!(
        !apply_setting(&pool, &cap).await,
        "the default: nothing new"
    );
    set_setting(&pool, "max_resolution", "1080").await.unwrap();
    assert!(apply_setting(&pool, &cap).await);
    assert_eq!(cap.max_height(), 1080);
    assert!(!apply_setting(&pool, &cap).await, "nothing changed");
    set_setting(&pool, "max_resolution", "").await.unwrap();
    assert!(apply_setting(&pool, &cap).await);
    assert_eq!(cap.max_height(), 2160, "automatic");
}

#[tokio::test]
async fn an_unreadable_setting_changes_nothing() {
    let pool = settings_pool().await;
    let cap = DecodeCap::default();
    cap.set_max_height(720);
    pool.close().await;
    assert!(!apply_setting(&pool, &cap).await);
    assert_eq!(cap.max_height(), 720, "the last applied cap");
}

#[tokio::test]
async fn the_settings_task_applies_every_change_until_shutdown() {
    let pool = settings_pool().await;
    let cap = Arc::new(DecodeCap::default());
    let (shutdown, _) = broadcast::channel(1);
    let task = tokio::spawn(run_settings_task(
        pool.clone(),
        cap.clone(),
        shutdown.subscribe(),
        Duration::from_millis(5),
    ));
    set_setting(&pool, "max_resolution", "1080").await.unwrap();
    eventually("the new cap applied", || cap.max_height() == 1080).await;
    set_setting(&pool, "max_resolution", "").await.unwrap();
    eventually("back to automatic", || cap.max_height() == 2160).await;
    shutdown.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(20), task)
        .await
        .expect("the task ends on shutdown")
        .unwrap();
    assert_eq!(VIDEO_DECODE_SETTINGS_POLL, Duration::from_secs(5));
}

#[tokio::test]
async fn the_startup_applies_the_stored_cap_to_the_process_value() {
    assert!(Arc::ptr_eq(&global(), &global()), "one process value");
    let pool = settings_pool().await;
    set_setting(&pool, "max_resolution", "1080").await.unwrap();
    let (shutdown, _) = broadcast::channel(1);
    start(&pool, &shutdown).await;
    assert_eq!(global().max_height(), 1080, "applied before start returns");
    assert_eq!(status().max_height, 1080, "the status reads it");
    // Leave the process value as a fresh process has it (the task, polling
    // every 5 s, reads the same until the test's runtime ends).
    set_setting(&pool, "max_resolution", "").await.unwrap();
    global().set_max_height(2160);
    let _ = shutdown.send(());
}

#[test]
fn the_status_carries_the_cap_and_the_counters() {
    let cap = DecodeCap::default();
    cap.set_max_height(1080);
    let stats = HwDecodeStats {
        requested: 7,
        gpu_decodes: 4,
        mf_software: 1,
        open_fallbacks: 1,
        mid_stream_fallbacks: 2,
        path_changes: 5,
        last_fallback: Some("mid-stream: device removed".into()),
        scaled_opens: 9,
        scale_refusals: 3,
        resident_opens: 4,
    };
    let rows = vec![PipelineDecode {
        playlist_id: 5,
        gpu_decoding: true,
        ring: Some(RingStatus {
            slots: 20,
            vram_mb: 249,
            ..RingStatus::default()
        }),
    }];
    assert_eq!(
        status_of(
            &cap,
            stats,
            rows.clone(),
            2,
            DetachedCounts {
                stuck: 3,
                stuck_now: 1,
            },
        ),
        VideoDecodeStatus {
            hw_requested: 7,
            gpu_decodes: 4,
            mf_software: 1,
            open_fallbacks: 1,
            mid_stream_fallbacks: 2,
            path_changes: 5,
            last_fallback: Some("mid-stream: device removed".into()),
            max_height: 1080,
            scaled_opens: 9,
            scale_refusals: 3,
            gpu_resident_opens: 4,
            vram_refusals: 2,
            pipelines: rows,
            stuck_video_readers: 3,
            stuck_video_readers_now: 1,
        }
    );
}

#[test]
fn the_process_status_reads_the_decoders_counters() {
    sp_decoder::hw_counters().requested();
    assert!(status().hw_requested >= 1);
}

#[test]
fn the_status_serializes_to_the_documented_json() {
    let json = serde_json::to_value(VideoDecodeStatus {
        hw_requested: 3,
        gpu_decodes: 2,
        mf_software: 0,
        open_fallbacks: 1,
        mid_stream_fallbacks: 0,
        path_changes: 4,
        last_fallback: Some("open: no video device".into()),
        max_height: 1080,
        scaled_opens: 6,
        scale_refusals: 2,
        gpu_resident_opens: 5,
        vram_refusals: 8,
        pipelines: vec![PipelineDecode {
            playlist_id: 7,
            gpu_decoding: true,
            ring: Some(RingStatus {
                slots: 20,
                in_use: 12,
                waits: 1,
                full: 0,
                dead: false,
                copy_us_p99: Some(380),
                vram_mb: 249,
            }),
        }],
        stuck_video_readers: 2,
        stuck_video_readers_now: 1,
    })
    .unwrap();
    assert_eq!(json["hw_requested"], 3);
    assert_eq!(json["gpu_decodes"], 2);
    assert_eq!(json["mf_software"], 0);
    assert_eq!(json["open_fallbacks"], 1);
    assert_eq!(json["mid_stream_fallbacks"], 0);
    assert_eq!(json["path_changes"], 4);
    assert_eq!(json["last_fallback"], "open: no video device");
    assert_eq!(json["max_height"], 1080);
    assert_eq!(json["scaled_opens"], 6);
    assert_eq!(json["scale_refusals"], 2);
    assert_eq!(json["vram_refusals"], 8);
    // #279 P3a.
    assert_eq!(json["gpu_resident_opens"], 5);
    let row = &json["pipelines"][0];
    assert_eq!(row["playlist_id"], 7);
    assert_eq!(row["gpu_decoding"], true);
    for (key, value) in [
        ("slots", 20),
        ("in_use", 12),
        ("waits", 1),
        ("full", 0),
        ("copy_us_p99", 380),
        ("vram_mb", 249),
    ] {
        assert_eq!(row["ring"][key], value, "{key}");
    }
    assert_eq!(row["ring"]["dead"], false);
    // #319.
    assert_eq!(json["stuck_video_readers"], 2);
    assert_eq!(json["stuck_video_readers_now"], 1);
    // A block from an older build, missing keys: each reads as its zero.
    let old: VideoDecodeStatus = serde_json::from_str(r#"{"hw_requested": 4}"#).unwrap();
    assert_eq!(
        old,
        VideoDecodeStatus {
            hw_requested: 4,
            ..VideoDecodeStatus::default()
        }
    );
}

/// `GET /api/v1/status` carries the block, through the real router.
#[tokio::test]
async fn the_status_route_carries_the_video_decode_block() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    sp_decoder::hw_counters().requested();
    let state = crate::api::routes::tests::test_state().await;
    let resp = crate::api::router(state, None)
        .oneshot(
            Request::builder()
                .uri("/api/v1/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let block = &json["video_decode"];
    assert!(block["hw_requested"].as_u64().unwrap() >= 1, "{json}");
    for key in [
        "gpu_decodes",
        "mf_software",
        "open_fallbacks",
        "mid_stream_fallbacks",
        "path_changes",
        "max_height",
        "scaled_opens",
        "scale_refusals",
        "gpu_resident_opens",
    ] {
        assert!(block[key].is_u64(), "{key}: {json}");
    }
    for gone in ["hw_decode", "video_decode", "gpu_resident_blocked"] {
        assert!(block[gone].is_null(), "{gone} echoed a setting: {json}");
    }
    assert!(block["pipelines"].is_array(), "{json}");
}
