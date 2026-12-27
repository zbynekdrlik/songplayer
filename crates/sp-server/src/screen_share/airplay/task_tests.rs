//! #364: the task's settings read and status.

use sp_core::screen_share_airplay as cfg;

use super::*;
use crate::db::models::{get_setting, set_setting};

async fn pool() -> SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    pool
}

#[tokio::test]
async fn off_reads_the_defaults_and_makes_no_pin() {
    let pool = pool().await;
    let w = read_wanted(&pool, || unreachable!("no PIN is made while off"))
        .await
        .unwrap();
    assert_eq!(
        w,
        Wanted {
            enabled: false,
            name: "SongPlayer".into(),
            pin: String::new()
        }
    );
    assert_eq!(
        get_setting(&pool, cfg::SETTING_AIRPLAY_PIN).await.unwrap(),
        None
    );
}

#[tokio::test]
async fn switched_on_with_no_pin_makes_one_and_stores_it() {
    let pool = pool().await;
    set_setting(&pool, cfg::SETTING_AIRPLAY_ENABLED, "true")
        .await
        .unwrap();
    set_setting(&pool, cfg::SETTING_AIRPLAY_NAME, "Sála")
        .await
        .unwrap();
    let w = read_wanted(&pool, || "0719".to_string()).await.unwrap();
    assert!(w.enabled);
    assert_eq!(w.name, "Sála");
    assert_eq!(w.pin, "0719");
    assert_eq!(
        get_setting(&pool, cfg::SETTING_AIRPLAY_PIN)
            .await
            .unwrap()
            .as_deref(),
        Some("0719")
    );
    // the stored one is kept from then on
    let again = read_wanted(&pool, || unreachable!("the stored PIN stands"))
        .await
        .unwrap();
    assert_eq!(again.pin, "0719");
}

#[tokio::test]
async fn a_receiver_with_no_name_is_listed_by_the_nodes() {
    let pool = pool().await;
    set_setting(&pool, sp_core::config::SETTING_NODE_NAME, "snv")
        .await
        .unwrap();
    assert_eq!(read_stored(&pool).await.unwrap().name, "SongPlayer SNV");
}

#[tokio::test]
async fn a_stored_pin_that_is_no_pin_is_replaced() {
    let pool = pool().await;
    set_setting(&pool, cfg::SETTING_AIRPLAY_ENABLED, "true")
        .await
        .unwrap();
    set_setting(&pool, cfg::SETTING_AIRPLAY_PIN, "12")
        .await
        .unwrap();
    let w = read_wanted(&pool, || "4444".to_string()).await.unwrap();
    assert_eq!(w.pin, "4444");
}

#[test]
fn the_status_carries_every_part() {
    let wanted = Wanted {
        enabled: true,
        name: "Sála".into(),
        pin: "0719".into(),
    };
    let child = ChildStatus {
        state: "running",
        reason: None,
        pid: Some(7),
        starts: 2,
        exits: 1,
    };
    let feed = FeedCounts {
        video_packets: 10,
        audio_packets: 20,
        bad_packets: 3,
        sessions: 1,
        refused: 4,
        filled_frames: 5,
        stale_frames: 6,
        relays: 7,
        new_streams: 1,
        sound_moves: 0,
    };
    let depay = DepayCounts {
        units: 8,
        broken: 9,
        lost: 11,
        stale: 12,
        restarts: 13,
    };
    let s = status_of(&wanted, &child, &feed, &depay);
    assert_eq!(
        s,
        AirplayStatus {
            enabled: true,
            state: "running".into(),
            reason: None,
            name: "Sála".into(),
            pin: Some("0719".into()),
            pid: Some(7),
            starts: 2,
            exits: 1,
            video_packets: 10,
            audio_packets: 20,
            bad_packets: 3,
            units: 8,
            broken_units: 9,
            lost_packets: 11,
            filled_frames: 5,
            stale_frames: 6,
            relays: 7,
            refused: 4,
            new_streams: 1,
            video_restarts: 13,
        }
    );
    let off = Wanted {
        enabled: false,
        pin: String::new(),
        ..wanted
    };
    assert_eq!(status_of(&off, &child, &feed, &depay).pin, None);
}

#[test]
fn the_refusing_launcher_names_why() {
    let mut r = Refusing("the bundle is not installed".into());
    assert_eq!(
        r.launch(&[]).err().as_deref(),
        Some("the bundle is not installed")
    );
}

/// A database that does not answer is no "switched off".
#[tokio::test]
async fn a_failed_read_is_an_error_not_off() {
    let pool = crate::db::create_memory_pool().await.unwrap();
    // no migrations: the settings table is not there
    assert!(read_stored(&pool).await.is_err());
    assert!(read_wanted(&pool, || unreachable!("no PIN")).await.is_err());
}
