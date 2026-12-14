//! #355: the register plays the active set; a switch moves only the
//! playlists whose sound differs.

use sp_core::audio_fx::PlaylistFx;
use sp_core::audio_fx_profile::{FxProfile, SETTING_AUDIO_FX_PROFILE};

use super::{active_fx, active_set, announce, apply, pp_count, run, status, sync};
use crate::db::models_playlist_fx::set_playlist_fx;
use crate::db::models_playlist_fx_profiles::{PROFILE_PP, replace_profile};
use crate::playback::playlist_fx::{FxRegister, load_all};

fn gain(db: f64) -> PlaylistFx {
    PlaylistFx {
        gain_db: db,
        eq: Vec::new(),
    }
}

async fn set_profile(pool: &sqlx::SqlitePool, value: &str) {
    crate::db::models::set_setting(pool, SETTING_AUDIO_FX_PROFILE, value)
        .await
        .unwrap();
}

/// Three playlists: 1 and 2 with a sound of their own, 3 untouched; PP's
/// copy for 1 (another sound) and 3 (one), none for 2.
async fn pool() -> sqlx::SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO playlists (id, name, youtube_url) \
         VALUES (1, 'ytfast', 'u1'), (2, 'ytslow', 'u2'), (3, 'ytlive', 'u3')",
    )
    .execute(&pool)
    .await
    .unwrap();
    set_playlist_fx(&pool, 1, &gain(-2.0)).await.unwrap();
    set_playlist_fx(&pool, 2, &gain(-4.0)).await.unwrap();
    let copies = [(1, gain(-8.0)), (3, gain(3.0))];
    replace_profile(
        &pool,
        PROFILE_PP,
        "pp",
        1_000,
        0.0,
        &copies,
        &["yt90s".to_string()],
    )
    .await
    .unwrap();
    pool
}

#[test]
fn a_copy_plays_only_under_pp() {
    let (own, copy) = (gain(-1.0), gain(-9.0));
    assert_eq!(
        active_fx(FxProfile::Pp, own.clone(), Some(copy.clone())),
        (FxProfile::Pp, copy.clone())
    );
    assert_eq!(
        active_fx(FxProfile::Pp, own.clone(), None),
        (FxProfile::Snv, own.clone())
    );
    assert_eq!(
        active_fx(FxProfile::Snv, own.clone(), Some(copy)),
        (FxProfile::Snv, own)
    );
}

#[tokio::test]
async fn snv_is_the_default_and_pp_takes_the_copies() {
    let pool = pool().await;
    let set = active_set(&pool).await.unwrap();
    assert_eq!(set.profile, FxProfile::Snv);
    assert_eq!(
        set.playlists,
        vec![
            (1, FxProfile::Snv, gain(-2.0)),
            (2, FxProfile::Snv, gain(-4.0)),
            (3, FxProfile::Snv, PlaylistFx::default()),
        ]
    );
    set_profile(&pool, "pp").await;
    let set = active_set(&pool).await.unwrap();
    assert_eq!(set.profile, FxProfile::Pp);
    assert_eq!(
        set.playlists,
        vec![
            (1, FxProfile::Pp, gain(-8.0)),
            (2, FxProfile::Snv, gain(-4.0)),
            (3, FxProfile::Pp, gain(3.0)),
        ]
    );
    assert_eq!(pp_count(&set), 2);
}

#[tokio::test]
async fn startup_under_pp_loads_pps_copies() {
    let pool = pool().await;
    set_profile(&pool, "pp").await;
    let register = FxRegister::default();
    assert_eq!(load_all(&pool, &register).await, 3);
    assert_eq!(register.slot(1).read().1, gain(-8.0));
    assert_eq!(register.slot(2).read().1, gain(-4.0));
    assert_eq!(register.slot(3).read().1, gain(3.0));
}

#[tokio::test]
async fn a_switch_moves_only_the_playlists_whose_sound_differs() {
    let pool = pool().await;
    let register = FxRegister::default();
    load_all(&pool, &register).await;
    let generations = |r: &FxRegister| [1, 2, 3].map(|id| r.slot(id).generation());
    let before = generations(&register);
    // Nothing changed: no slot moves.
    assert_eq!(sync(&pool, &register).await.unwrap().1, 0);
    assert_eq!(generations(&register), before);

    set_profile(&pool, "pp").await;
    let (set, changed) = sync(&pool, &register).await.unwrap();
    assert_eq!((set.profile, changed), (FxProfile::Pp, 2));
    let after = generations(&register);
    assert_eq!(after[0], before[0] + 1);
    assert_eq!(
        after[1], before[1],
        "no copy: playlist 2 keeps its own, untouched"
    );
    assert_eq!(after[2], before[2] + 1);
    assert_eq!(register.slot(1).read().1, gain(-8.0));

    set_profile(&pool, "snv").await;
    assert_eq!(sync(&pool, &register).await.unwrap().1, 2);
    assert_eq!(register.slot(1).read().1, gain(-2.0));
    assert_eq!(register.slot(3).read().1, PlaylistFx::default());
}

#[tokio::test]
async fn apply_counts_and_skips_an_unchanged_slot() {
    let register = FxRegister::default();
    register.set(5, gain(1.0));
    let generation = register.slot(5).generation();
    let set = super::ActiveSet {
        profile: FxProfile::Snv,
        playlists: vec![
            (5, FxProfile::Snv, gain(1.0)),
            (6, FxProfile::Snv, gain(2.0)),
        ],
    };
    assert_eq!(apply(&register, &set), 1);
    assert_eq!(register.slot(5).generation(), generation);
    assert!(!register.set_if_changed(6, gain(2.0)));
    assert!(register.set_if_changed(6, gain(2.5)));
}

#[tokio::test]
async fn the_status_names_the_set_the_receipt_and_the_playlists_without_a_copy() {
    let pool = pool().await;
    set_profile(&pool, "pp").await;
    let s = status(&pool, 5_000).await;
    assert_eq!(s.active, FxProfile::Pp);
    assert_eq!(s.pp_received_at_ms, Some(1_000));
    assert_eq!(s.pp_from_node.as_deref(), Some("pp"));
    assert_eq!(s.pp_copies, 2);
    assert_eq!(s.pp_unmatched, vec!["yt90s".to_string()]);
    assert_eq!(s.without_pp_copy, vec!["ytslow".to_string()]);
    assert_eq!(s.now_ms, 5_000);
    assert!(s.push.is_none());
}

#[tokio::test]
async fn a_status_with_nothing_pushed_says_so() {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    sqlx::query("INSERT INTO playlists (id, name, youtube_url) VALUES (1, 'ytfast', 'u1')")
        .execute(&pool)
        .await
        .unwrap();
    let s = status(&pool, 1).await;
    assert_eq!(s.active, FxProfile::Snv);
    assert_eq!((s.pp_received_at_ms, s.pp_copies), (None, 0));
    assert!(
        s.without_pp_copy.is_empty(),
        "nothing came: no playlist lacks a copy"
    );
}

#[test]
fn a_pass_is_announced_at_the_first_and_at_each_change() {
    assert!(announce(None, FxProfile::Snv));
    assert!(!announce(Some(FxProfile::Snv), FxProfile::Snv));
    assert!(announce(Some(FxProfile::Snv), FxProfile::Pp));
    assert!(!announce(Some(FxProfile::Pp), FxProfile::Pp));
}

/// The pass itself: a switch to `pp` reaches the register within a pass,
/// and a shutdown ends it.
#[tokio::test]
async fn the_pass_follows_a_switch_and_ends_on_shutdown() {
    let pool = pool().await;
    let register: &'static FxRegister = Box::leak(Box::new(FxRegister::default()));
    load_all(&pool, register).await;
    let (tx, rx) = tokio::sync::broadcast::channel::<()>(1);
    let every = std::time::Duration::from_millis(10);
    let task = tokio::spawn(run(pool.clone(), register, every, rx));
    set_profile(&pool, "pp").await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while register.slot(1).read().1 != gain(-8.0) {
        assert!(
            std::time::Instant::now() < deadline,
            "the switch never reached the register"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    tx.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), task)
        .await
        .expect("the pass ends on shutdown")
        .unwrap();
}

/// #358: only a PATCH that stores `pp` while another profile was active
/// loads PP's copy; keeping `pp`, another key, or `snv` does not.
#[test]
fn only_a_switch_into_pp_loads_the_copy() {
    use super::enters_pp;
    let w = |k: &str, v: &str| vec![(k.to_string(), v.to_string())];
    assert!(enters_pp(FxProfile::Snv, &w("audio_fx_profile", "pp")));
    assert!(!enters_pp(FxProfile::Pp, &w("audio_fx_profile", "pp")));
    assert!(!enters_pp(FxProfile::Snv, &w("audio_fx_profile", "snv")));
    assert!(!enters_pp(FxProfile::Snv, &w("gemini_model", "pp")));
    assert!(!enters_pp(FxProfile::Pp, &w("audio_fx_profile", "snv")));
}

/// #389: a presentation plays its own volume + the global presentation
/// gain under either set; a song playlist never takes it; 0 dB / unset
/// changes nothing.
#[tokio::test]
async fn a_presentation_plays_its_own_volume_with_the_global_gain() {
    use sp_core::presentation_gain::SETTING_PRESENTATION_GAIN_DB;
    let pool = pool().await;
    sqlx::query(
        "INSERT INTO playlists (id, name, youtube_url, kind) \
         VALUES (4, 'fotky', '', 'presentation')",
    )
    .execute(&pool)
    .await
    .unwrap();
    set_playlist_fx(&pool, 4, &gain(-2.0)).await.unwrap();
    let plays = |set: &super::ActiveSet, id: i64| {
        set.playlists
            .iter()
            .find(|p| p.0 == id)
            .map(|p| p.2.gain_db)
            .unwrap()
    };

    let set = active_set(&pool).await.unwrap();
    assert_eq!((plays(&set, 4), plays(&set, 1)), (-2.0, -2.0), "unset: own");

    crate::db::models::set_setting(&pool, SETTING_PRESENTATION_GAIN_DB, "-6")
        .await
        .unwrap();
    let set = active_set(&pool).await.unwrap();
    assert_eq!(
        (plays(&set, 4), plays(&set, 1), plays(&set, 2)),
        (-8.0, -2.0, -4.0),
        "the presentation only"
    );
    // Under PP's set: the presentation has no copy, so its own + global.
    set_profile(&pool, "pp").await;
    let set = active_set(&pool).await.unwrap();
    assert_eq!((plays(&set, 4), plays(&set, 1)), (-8.0, -8.0));

    // The register follows the pass, and back at 0 dB it is the own again.
    let register = FxRegister::default();
    sync(&pool, &register).await.unwrap();
    assert_eq!(register.slot(4).read().1.gain_db, -8.0);
    crate::db::models::set_setting(&pool, SETTING_PRESENTATION_GAIN_DB, "")
        .await
        .unwrap();
    sync(&pool, &register).await.unwrap();
    assert_eq!(register.slot(4).read().1, gain(-2.0));
}

/// #389 review: under `pp` a presentation that takes PP's copy (or an edit
/// of it made here) plays with PP's global presentation gain (the one its
/// last push carried, -4 dB here); one PP sent no copy of plays its own row
/// or an edit of its own with this node's (-6 dB). Under `snv` every one
/// plays its own + this node's gain.
#[tokio::test]
async fn under_pp_a_copied_presentation_plays_with_pps_gain() {
    use crate::db::models_playlist_fx_profiles::{PROFILE_PP_EDIT, set_copy};
    use sp_core::presentation_gain::SETTING_PRESENTATION_GAIN_DB;
    let pool = pool().await;
    // 4 no copy, 5 PP's copy, 6 PP's copy + an edit here, 7 an edit of its own.
    sqlx::query(
        "INSERT INTO playlists (id, name, youtube_url, kind) VALUES \
         (4, 'p4', '', 'presentation'), (5, 'p5', '', 'presentation'), \
         (6, 'p6', '', 'presentation'), (7, 'p7', '', 'presentation')",
    )
    .execute(&pool)
    .await
    .unwrap();
    for id in 4..=7 {
        set_playlist_fx(&pool, id, &gain(-2.0)).await.unwrap();
    }
    let copies = [(1, gain(-8.0)), (5, gain(-9.0)), (6, gain(-9.0))];
    replace_profile(&pool, PROFILE_PP, "pp", 1_000, -4.0, &copies, &[])
        .await
        .unwrap();
    set_copy(&pool, 6, PROFILE_PP_EDIT, &gain(-1.0), 2_000, "local")
        .await
        .unwrap();
    set_copy(&pool, 7, PROFILE_PP_EDIT, &gain(-3.0), 2_000, "local")
        .await
        .unwrap();
    crate::db::models::set_setting(&pool, SETTING_PRESENTATION_GAIN_DB, "-6")
        .await
        .unwrap();
    let plays = |set: &super::ActiveSet| -> Vec<f64> {
        (4..=7)
            .map(|id| set.playlists.iter().find(|p| p.0 == id).unwrap().2.gain_db)
            .collect()
    };
    set_profile(&pool, "pp").await;
    let set = active_set(&pool).await.unwrap();
    assert_eq!(plays(&set), vec![-8.0, -13.0, -5.0, -9.0]);
    set_profile(&pool, "snv").await;
    let set = active_set(&pool).await.unwrap();
    assert_eq!(plays(&set), vec![-8.0; 4], "own + this node's gain");
}

/// #389 review: the status names PP's global presentation gain from its
/// last push (none before one came).
#[tokio::test]
async fn the_status_names_pps_presentation_gain() {
    let pool = pool().await;
    let status = super::status(&pool, 5_000).await;
    assert_eq!(
        status.pp_presentation_gain_db,
        Some(0.0),
        "pool() pushed at 0 dB"
    );
    replace_profile(&pool, PROFILE_PP, "pp", 2_000, -6.0, &[], &[])
        .await
        .unwrap();
    let status = super::status(&pool, 5_000).await;
    assert_eq!(status.pp_presentation_gain_db, Some(-6.0));
    let empty = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&empty).await.unwrap();
    assert_eq!(
        super::status(&empty, 5_000).await.pp_presentation_gain_db,
        None
    );
}
