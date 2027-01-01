//! #221 L1: what is on air — the resolver, and the program bus's on-air
//! publication (every cut, the startup selection, `persist_and_cut`, the
//! restore). Wired via `#[cfg(test)] #[path = "program_on_air_tests.rs"] mod
//! tests;`.

use std::collections::BTreeSet;

use sp_core::config::{PROGRAM_BLANK_ID, PROGRAM_SHARE_ID, PROGRAM_SHARE_LABEL};
use sqlx::SqlitePool;

use super::*;
use crate::playback::program_bus::{
    ProgramBus, SETTING_PROGRAM_SOURCE, persist_and_change, persist_and_cut,
    restore_selected_source,
};
use crate::playback::wallclock::utc_now_100ns;

fn on_air(seq: u64, source: Option<i64>, scene: Option<&str>) -> OnAir {
    OnAir {
        seq,
        source,
        scene: scene.map(str::to_string),
        ..OnAir::default()
    }
}

/// #450: the held sound's playlist is on air beside the picture's, which
/// alone owns the wall; under Blank it is there alone, with no owner.
#[test]
fn a_held_sound_is_on_air_and_never_owns_the_wall() {
    let photos = OnAir {
        sound: Some(7),
        ..on_air(2, Some(1322), Some("sp-photos"))
    };
    assert_eq!(on_air_set(&photos), set(&[7, 1322]));
    assert_eq!(wall_owner(&photos), Some(1322));
    let black = OnAir {
        sound: Some(7),
        ..on_air(3, Some(PROGRAM_BLANK_ID), None)
    };
    assert_eq!(on_air_set(&black), set(&[7]));
    assert_eq!(wall_owner(&black), None);
}

/// #450: a start restores the held sound; one that can no longer go on
/// program is dropped.
#[tokio::test]
async fn the_restore_brings_the_held_sound_back_while_its_playlist_can_play() {
    let pool = pool().await;
    add_playlist(&pool, 5, "SP-photos").await;
    add_playlist(&pool, 7, "SP-fast").await;
    let restored = || async {
        let bus = ProgramBus::new();
        assert_eq!(restore_selected_source(&pool, &bus).await, Some(5));
        bus.on_air_now().sound
    };
    let bus = ProgramBus::new();
    let change = Change {
        picture: Some((5, None)),
        sound: Some(7),
    };
    persist_and_change(&pool, &bus, change).await.unwrap();
    assert_eq!(restored().await, Some(7));
    sqlx::query("UPDATE playlists SET is_active = 0 WHERE id = 7")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(restored().await, None, "an inactive playlist");
    sqlx::query("UPDATE playlists SET is_active = 1 WHERE id = 7")
        .execute(&pool)
        .await
        .unwrap();
    for bad in ["-2", "0", "x"] {
        let setting = crate::playback::program_bus::SETTING_PROGRAM_SOUND;
        crate::db::models::set_setting(&pool, setting, bad)
            .await
            .unwrap();
        assert_eq!(restored().await, None, "{bad}");
    }
    let change = Change {
        picture: None,
        sound: Some(7),
    };
    persist_and_change(&pool, &bus, change).await.unwrap();
    assert_eq!(restored().await, Some(7), "the picture stays persisted");
    persist_and_cut(&pool, &bus, 5, None).await.unwrap();
    assert_eq!(restored().await, None, "an ordinary cut ends it");
}

#[test]
fn the_resolver_names_the_scene_else_the_share_else_nothing() {
    assert_eq!(
        program_scene_name(&on_air(3, Some(7), Some("sp-fast"))).as_deref(),
        Some("sp-fast")
    );
    assert_eq!(
        program_scene_name(&on_air(4, Some(PROGRAM_SHARE_ID), Some("Slido"))).as_deref(),
        Some("Slido"),
        "the scene it was cut for comes first"
    );
    assert_eq!(
        program_scene_name(&on_air(5, Some(PROGRAM_SHARE_ID), None)).as_deref(),
        Some(PROGRAM_SHARE_LABEL)
    );
    assert_eq!(PROGRAM_SHARE_LABEL, "Zdieľanie NB");
    assert_eq!(
        program_scene_name(&on_air(6, Some(7), None)),
        None,
        "a playlist whose catalog names no scene"
    );
    assert_eq!(
        program_scene_name(&OnAir::default()),
        None,
        "nothing on air"
    );
    // #245: Blank is named "Blank" even when published with no scene.
    assert_eq!(
        program_scene_name(&on_air(7, Some(PROGRAM_BLANK_ID), None)).as_deref(),
        Some("Blank")
    );
}

#[test]
fn every_publication_counts_up_and_carries_the_source_and_the_scene() {
    let cut = |source, scene: Option<&str>| Change {
        picture: Some((source, scene.map(str::to_string))),
        sound: None,
    };
    let first = OnAir::default().after(cut(7, Some("sp-fast")));
    assert_eq!(first, on_air(1, Some(7), Some("sp-fast")));
    let second = first.after(cut(PROGRAM_SHARE_ID, None));
    assert_eq!(second, on_air(2, Some(PROGRAM_SHARE_ID), None));
    assert_eq!(second.after(cut(7, Some("sp-fast"))).seq, 3);
}

#[test]
fn a_fresh_bus_has_nothing_on_air() {
    let bus = ProgramBus::new();
    assert_eq!(bus.on_air_now(), OnAir::default());
    assert_eq!(*bus.on_air().borrow(), OnAir::default());
}

#[test]
fn the_startup_selection_is_published_before_anyone_subscribes() {
    // `restore_selected_source` runs before any task subscribes: a `send`
    // with no receiver would drop the value.
    let bus = ProgramBus::new();
    bus.select_initial(5, Some("sp-90s"));
    let rx = bus.on_air();
    assert_eq!(*rx.borrow(), on_air(1, Some(5), Some("sp-90s")));
    assert_eq!(bus.on_air_now(), on_air(1, Some(5), Some("sp-90s")));
    assert_eq!(bus.status().source, Some(5));
}

#[test]
fn every_cut_is_published_a_cut_to_the_source_on_air_too() {
    let bus = ProgramBus::new();
    bus.select_initial(3, Some("sp-slow"));
    let mut rx = bus.on_air();
    assert!(
        !rx.has_changed().unwrap(),
        "a new receiver has seen the value"
    );
    let now = utc_now_100ns();
    let st = bus.cut(7, now, Some("sp-fast"));
    assert_eq!((st.source, st.previous), (Some(7), Some(3)));
    assert!(rx.has_changed().unwrap());
    assert_eq!(*rx.borrow_and_update(), on_air(2, Some(7), Some("sp-fast")));
    // The same source again: the bus records nothing, the publication counts.
    let st = bus.cut(7, now, Some("sp-fast"));
    assert_eq!(
        st.health.cuts, 1,
        "a cut to the selected source is a bus no-op"
    );
    assert!(rx.has_changed().unwrap(), "yet it is published");
    assert_eq!(*rx.borrow_and_update(), on_air(3, Some(7), Some("sp-fast")));
}

#[test]
fn a_cut_to_the_source_on_air_keeps_it_and_names_the_new_scene() {
    let bus = ProgramBus::new();
    bus.select_initial(PROGRAM_SHARE_ID, Some("Slido"));
    let st = bus.cut(PROGRAM_SHARE_ID, utc_now_100ns(), Some("Trailer"));
    assert_eq!(st.source, Some(PROGRAM_SHARE_ID));
    assert_eq!(st.health.cuts, 0, "no mix: the source stays on air");
    let now = bus.on_air_now();
    assert_eq!(now, on_air(2, Some(PROGRAM_SHARE_ID), Some("Trailer")));
    assert_eq!(program_scene_name(&now).as_deref(), Some("Trailer"));
}

async fn pool() -> SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    pool
}

async fn add_playlist(pool: &SqlitePool, id: i64, ndi: &str) {
    sqlx::query(
        "INSERT INTO playlists (id, name, youtube_url, ndi_output_name, is_active)
         VALUES (?, ?, ?, ?, 1)",
    )
    .bind(id)
    .bind(format!("p{id}"))
    .bind(format!("https://youtube.com/playlist?list=p{id}"))
    .bind(ndi)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn persist_and_cut_publishes_the_scene_it_was_given() {
    let pool = pool().await;
    let bus = ProgramBus::new();
    let st = persist_and_cut(&pool, &bus, 7, Some("sp-fast"))
        .await
        .unwrap();
    assert_eq!(st.source, Some(7));
    assert_eq!(bus.on_air_now(), on_air(1, Some(7), Some("sp-fast")));
    let persisted = crate::db::models::get_setting(&pool, SETTING_PROGRAM_SOURCE)
        .await
        .unwrap();
    assert_eq!(persisted.as_deref(), Some("7"));
}

#[tokio::test]
async fn the_restore_publishes_the_playlists_catalog_scene() {
    let pool = pool().await;
    add_playlist(&pool, 5, "SP-90s").await;
    add_playlist(&pool, 7, "SP-fast").await;
    crate::db::models::set_setting(&pool, SETTING_PROGRAM_SOURCE, "5")
        .await
        .unwrap();
    let bus = ProgramBus::new();
    assert_eq!(restore_selected_source(&pool, &bus).await, Some(5));
    assert_eq!(bus.on_air_now(), on_air(1, Some(5), Some("sp-90s")));
}

/// #415: -1 was a program source of its own once: a start that finds it (or
/// any other id that is no source) selects nothing.
#[tokio::test]
async fn a_persisted_id_that_is_no_source_restores_nothing() {
    let pool = pool().await;
    for id in ["-1", "-4", "0"] {
        crate::db::models::set_setting(&pool, SETTING_PROGRAM_SOURCE, id)
            .await
            .unwrap();
        let bus = ProgramBus::new();
        assert_eq!(restore_selected_source(&pool, &bus).await, None, "{id}");
        assert_eq!(bus.on_air_now(), OnAir::default(), "{id}");
        assert_eq!(bus.status().source, None, "{id}");
    }
}

/// #245: a persisted Blank is restored, published as `Blank`, with no
/// playlist needed.
#[tokio::test]
async fn a_restored_blank_is_published_as_blank() {
    let pool = pool().await;
    crate::db::models::set_setting(&pool, SETTING_PROGRAM_SOURCE, "-2")
        .await
        .unwrap();
    let bus = ProgramBus::new();
    assert_eq!(
        restore_selected_source(&pool, &bus).await,
        Some(PROGRAM_BLANK_ID)
    );
    assert_eq!(
        bus.on_air_now(),
        on_air(1, Some(PROGRAM_BLANK_ID), Some("Blank"))
    );
}

fn set(pids: &[i64]) -> BTreeSet<i64> {
    pids.iter().copied().collect()
}

/// #221 B4 step 6: on air = SP-program's playlist alone, which also owns the
/// wall. The screen share (-3) is no playlist, and nothing selected is none.
#[test]
fn on_air_is_sp_program_s_playlist_alone_and_it_owns_the_wall() {
    let fast = on_air(2, Some(7), Some("sp-fast"));
    assert_eq!(on_air_set(&fast), set(&[7]));
    assert_eq!(wall_owner(&fast), Some(7));
    let named = on_air(3, Some(PROGRAM_SHARE_ID), Some("Slido"));
    assert_eq!(on_air_set(&named), set(&[]), "the share");
    assert_eq!(wall_owner(&named), None);
    // #245: Blank is no playlist either: nothing on air, nobody owns the
    // wall, and a cut from a playlist to it turns that playlist OFF.
    let blank = on_air(4, Some(PROGRAM_BLANK_ID), Some("Blank"));
    assert_eq!(on_air_set(&blank), set(&[]), "Blank");
    assert_eq!(wall_owner(&blank), None);
    assert_eq!(
        on_air_changes(
            &on_air_set(&fast),
            &on_air_set(&blank),
            Some(PROGRAM_BLANK_ID)
        ),
        vec![(7, false)]
    );
    let share = on_air(4, Some(PROGRAM_SHARE_ID), None);
    assert_eq!((on_air_set(&share), wall_owner(&share)), (set(&[]), None));
    assert_eq!(on_air_set(&OnAir::default()), set(&[]), "nothing yet");
    assert_eq!(wall_owner(&OnAir::default()), None);
}

/// #221 L4b: OFF for every playlist that left, then ON for every playlist
/// that entered and for the source just cut to (the re-kick), each part
/// ascending. Review round 1: a member nobody cut to is never re-kicked.
#[test]
fn a_change_is_off_for_what_left_then_on_for_what_entered_and_the_cut_source() {
    assert!(on_air_changes(&set(&[]), &set(&[]), None).is_empty());
    assert_eq!(
        on_air_changes(&set(&[]), &set(&[7]), None),
        vec![(7, true)],
        "the restored program"
    );
    assert_eq!(
        on_air_changes(&set(&[7]), &set(&[4]), Some(4)),
        vec![(7, false), (4, true)],
        "a press p→q: p off first, then q"
    );
    assert_eq!(
        on_air_changes(&set(&[7]), &set(&[4, 7]), Some(4)),
        vec![(4, true)],
        "q only; a member nobody cut to is not re-kicked"
    );
    assert_eq!(
        on_air_changes(&set(&[7]), &set(&[4, 7]), None),
        vec![(4, true)],
        "a playlist that entered without a cut"
    );
    assert_eq!(
        on_air_changes(&set(&[4, 7]), &set(&[4]), None),
        vec![(7, false)],
        "off only"
    );
    assert_eq!(
        on_air_changes(&set(&[4, 7]), &set(&[4]), Some(4)),
        vec![(7, false), (4, true)],
        "off first"
    );
    assert_eq!(
        on_air_changes(&set(&[4]), &set(&[4]), Some(4)),
        vec![(4, true)],
        "a press of the scene already on air: the re-kick"
    );
    assert!(
        on_air_changes(&set(&[4]), &set(&[4]), None).is_empty(),
        "no cut: nothing re-kicked"
    );
    assert!(
        on_air_changes(&set(&[4]), &set(&[4]), Some(-3)).is_empty(),
        "a cut source that is no member (the screen share) re-kicks nobody"
    );
    assert!(
        on_air_changes(&set(&[4]), &set(&[4]), Some(9)).is_empty(),
        "a cut source that is not on air is never ON"
    );
    assert_eq!(
        on_air_changes(&set(&[2, 9, 4]), &set(&[5, 3]), Some(5)),
        vec![(2, false), (4, false), (9, false), (3, true), (5, true)]
    );
    assert_eq!(
        on_air_changes(&set(&[4]), &set(&[]), None),
        vec![(4, false)]
    );
}
