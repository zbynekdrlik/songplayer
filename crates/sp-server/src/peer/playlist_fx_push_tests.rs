//! #355: PP's push over real HTTP to a real SNV node.

use sp_core::audio_fx::{BandKind, EqBand, PlaylistFx};
use sp_core::audio_fx_profile::{FxPushStatus, SETTING_AUDIO_FX_PROFILE};
use sp_core::config::SETTING_PEER_TRANSFERS_PAUSED;

use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

use super::{
    DEBOUNCE, EVERY, LogKind, MAX_DEBOUNCE, Outcome, RETRY, changed, last, log_kind, news,
    next_after, next_push, push_once, pushed_playlists, run, wake,
};
use crate::db::models_playlist_fx::set_playlist_fx;
use crate::db::models_playlist_fx_profiles::{PROFILE_PP, copies, copy_of};
use crate::peer::rig::{OTHER_KEY, SNV_KEY, TestNode, set};

fn shaped() -> PlaylistFx {
    PlaylistFx {
        gain_db: -3.5,
        eq: vec![EqBand {
            kind: BandKind::HighShelf,
            freq_hz: 8000.0,
            gain_db: 2.0,
            q: 0.707,
            enabled: true,
        }],
    }
}

/// SNV serving, PP listing it as `snv`; PP's playlist 1 has a sound, a
/// YouTube URL whose id SNV's playlist 2 shares (another name), and a
/// kind-`test` playlist that is never sent.
async fn two_nodes(pp_key: &str) -> (TestNode, TestNode) {
    let snv = TestNode::start("snv", Some(SNV_KEY)).await;
    let pp = TestNode::start("pp", None).await;
    pp.set_peers(&[snv.as_peer(pp_key)]).await;
    sqlx::query("UPDATE playlists SET youtube_url = 'https://youtube.com/playlist?list=PLshared9' WHERE id = 1")
        .execute(pp.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE playlists SET youtube_url = 'https://youtube.com/playlist?list=PLshared9', name = 'ytslow' WHERE id = 2")
        .execute(snv.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlists (id, name, youtube_url, kind) VALUES (9, 'SP-test', '', 'test')",
    )
    .execute(pp.pool())
    .await
    .unwrap();
    set_playlist_fx(pp.pool(), 1, &shaped()).await.unwrap();
    (snv, pp)
}

#[tokio::test]
async fn the_pushed_set_is_every_playlist_but_the_test_one() {
    let (_snv, pp) = two_nodes(SNV_KEY).await;
    let set = pushed_playlists(pp.pool()).await.unwrap();
    assert_eq!(set.len(), 2);
    assert_eq!(set[0].youtube_playlist_id.as_deref(), Some("PLshared9"));
    assert_eq!((set[0].name.as_str(), set[0].fx()), ("p1", shaped()));
    assert_eq!(
        (set[1].youtube_playlist_id.as_deref(), set[1].name.as_str()),
        (None, "p2")
    );
}

#[tokio::test]
async fn a_push_reaches_snv_matched_by_id_then_name_and_plays_under_pp() {
    let (snv, pp) = two_nodes(SNV_KEY).await;
    set(snv.pool(), SETTING_AUDIO_FX_PROFILE, "pp").await;
    let Outcome::Sent(status) = push_once(&pp.ex).await else {
        panic!("PP lists snv: it pushes");
    };
    assert!(status.ok, "{:?}", status.error);
    let now = crate::peer::wire::now_ms();
    assert!((now - 60_000..=now).contains(&status.at_ms), "stamped now");
    // PP's p1 is SNV's ytslow by its YouTube id (another name); PP's p2 has
    // no id and SNV no playlist named p2 (it is ytslow there): unmatched.
    assert_eq!(
        (status.peer.as_str(), status.sent, status.matched),
        ("snv", 2, 1)
    );
    assert_eq!(status.unmatched, vec!["p2".to_string()]);
    let stored = copies(snv.pool(), PROFILE_PP).await.unwrap();
    let ids: Vec<i64> = stored.iter().map(|c| c.playlist_id).collect();
    assert_eq!(ids, vec![2], "{stored:?}");
    assert_eq!(stored[0].fx, shaped());
    assert_eq!(snv.ex.fx.slot(2).read().1, shaped(), "pp: plays at once");
}

#[tokio::test]
async fn a_refused_key_is_retried_soon_a_paused_snv_after_its_retry_after() {
    let (_snv, pp) = two_nodes(OTHER_KEY).await;
    let outcome = push_once(&pp.ex).await;
    let Outcome::Sent(status) = &outcome else {
        panic!("sent");
    };
    assert!(!status.ok);
    assert_eq!(
        status.error.as_deref(),
        Some("refused this node's peer key (HTTP 401)")
    );
    assert_eq!(next_after(&outcome), RETRY);

    let (snv, pp) = two_nodes(SNV_KEY).await;
    set(snv.pool(), SETTING_PEER_TRANSFERS_PAUSED, "true").await;
    let Outcome::Sent(status) = push_once(&pp.ex).await else {
        panic!("sent");
    };
    assert_eq!(status.error.as_deref(), Some("paused there (HTTP 503)"));
    assert!(status.paused);
    let paused = Outcome::Sent(status);
    assert_eq!(
        next_after(&paused),
        EVERY,
        "a paused SNV: its Retry-After, 600 s"
    );
    assert!(copies(snv.pool(), PROFILE_PP).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_node_that_lists_no_snv_pushes_nothing() {
    let snv = TestNode::start("snv", Some(SNV_KEY)).await;
    assert_eq!(push_once(&snv.ex).await, Outcome::NotConfigured);
    let other = TestNode::start("other", Some(SNV_KEY)).await;
    let pp = TestNode::start("pp", None).await;
    pp.set_peers(&[other.as_peer(SNV_KEY)]).await;
    assert_eq!(push_once(&pp.ex).await, Outcome::NotConfigured);
    assert_eq!(next_after(&Outcome::NotConfigured), EVERY);
}

#[test]
fn only_a_push_that_says_something_new_is_news() {
    let ok = FxPushStatus {
        peer: "snv".to_string(),
        at_ms: 1,
        ok: true,
        sent: 3,
        matched: 3,
        unmatched: vec![],
        error: None,
        paused: false,
    };
    assert!(news(None, &ok));
    let later = FxPushStatus {
        at_ms: 99,
        ..ok.clone()
    };
    assert!(!news(Some(&ok), &later), "only the time moved");
    assert!(news(
        Some(&ok),
        &FxPushStatus {
            matched: 2,
            ..ok.clone()
        }
    ));
    assert!(news(
        Some(&ok),
        &FxPushStatus {
            sent: 4,
            ..ok.clone()
        }
    ));
    assert!(news(
        Some(&ok),
        &FxPushStatus {
            unmatched: vec!["x".into()],
            ..ok.clone()
        }
    ));
    let failed = FxPushStatus {
        ok: false,
        error: Some("e".into()),
        ..ok.clone()
    };
    assert!(news(Some(&ok), &failed));
    assert!(!news(
        Some(&failed),
        &FxPushStatus {
            at_ms: 5,
            ..failed.clone()
        }
    ));
    assert_eq!(next_after(&Outcome::Sent(ok)), EVERY);
}

#[test]
fn a_push_is_logged_once_per_change() {
    let ok = FxPushStatus {
        peer: "snv".to_string(),
        ok: true,
        sent: 2,
        matched: 2,
        ..Default::default()
    };
    let failed = FxPushStatus {
        ok: false,
        error: Some("e".into()),
        ..ok.clone()
    };
    assert_eq!(log_kind(None, &ok), LogKind::Info);
    assert_eq!(log_kind(Some(&ok), &ok), LogKind::Quiet);
    assert_eq!(log_kind(Some(&ok), &failed), LogKind::Warn);
    assert_eq!(log_kind(None, &failed), LogKind::Warn);
    assert_eq!(
        log_kind(Some(&failed), &failed),
        LogKind::Quiet,
        "no WARN per retry"
    );
    assert_eq!(log_kind(Some(&failed), &ok), LogKind::Info);
}

/// The edits' wake-up keeps a ring for the next wait (a permit), so an edit
/// made while a push runs is never lost.
#[tokio::test]
async fn an_edit_rings_the_wake_up() {
    changed();
    tokio::time::timeout(Duration::from_secs(5), wake().notified())
        .await
        .expect("changed() rang the wake-up");
}

#[tokio::test(start_paused = true)]
async fn the_next_push_waits_for_quiet_edits_but_not_forever() {
    let (_tx, mut rx) = tokio::sync::broadcast::channel::<()>(1);
    let ring: &'static Notify = Box::leak(Box::new(Notify::new()));
    // No edit: the wait.
    let start = Instant::now();
    assert!(next_push(Duration::from_secs(7), ring, &mut rx).await);
    assert_eq!(start.elapsed(), Duration::from_secs(7));
    // One edit: DEBOUNCE after it.
    ring.notify_one();
    let start = Instant::now();
    assert!(next_push(EVERY, ring, &mut rx).await);
    assert_eq!(start.elapsed(), DEBOUNCE);
    // An edit every second never goes quiet: MAX_DEBOUNCE after the first.
    let ringer = tokio::spawn(async move {
        for _ in 0..30 {
            ring.notify_one();
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    tokio::task::yield_now().await;
    let start = Instant::now();
    assert!(next_push(EVERY, ring, &mut rx).await);
    assert_eq!(start.elapsed(), MAX_DEBOUNCE);
    ringer.abort();
}

#[tokio::test(start_paused = true)]
async fn the_next_push_ends_on_shutdown() {
    let (tx, mut rx) = tokio::sync::broadcast::channel::<()>(1);
    let ring: &'static Notify = Box::leak(Box::new(Notify::new()));
    tx.send(()).unwrap();
    assert!(!next_push(EVERY, ring, &mut rx).await);
    // And while it waits for quiet edits.
    ring.notify_one();
    let stop = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        tx.send(()).unwrap();
    });
    assert!(!next_push(EVERY, ring, &mut rx).await);
    stop.await.unwrap();
}

/// The loop itself over real HTTP: the first push at once (`first_after`
/// zero), an edit pushes again, the last push is kept for the status, and
/// a shutdown ends it.
#[tokio::test]
async fn the_push_loop_pushes_at_its_start_and_after_an_edit() {
    let (snv, pp) = two_nodes(SNV_KEY).await;
    let (tx, rx) = tokio::sync::broadcast::channel::<()>(1);
    let ring: &'static Notify = Box::leak(Box::new(Notify::new()));
    let task = tokio::spawn(run(pp.ex.clone(), rx, Duration::ZERO, ring));
    let receipt_at = || async {
        crate::db::models_playlist_fx_profiles::receipt(snv.pool(), PROFILE_PP)
            .await
            .unwrap()
            .map(|r| r.received_at_ms)
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let first = loop {
        // The loop stores its status after SNV's answer: wait for both.
        let stored = last().is_some_and(|s| s.peer == "snv" && s.ok && s.sent == 2);
        if let (Some(at), true) = (receipt_at().await, stored) {
            break at;
        }
        assert!(std::time::Instant::now() < deadline, "no first push");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    tokio::time::sleep(Duration::from_millis(5)).await;
    ring.notify_one();
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        if receipt_at().await.is_some_and(|at| at > first) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no push after the edit"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("the loop ends on shutdown")
        .unwrap();
}

/// The 600 s a paused SNV is waited out IS the peer API's `Retry-After`.
#[test]
fn a_paused_snv_is_waited_out_by_its_retry_after() {
    assert_eq!(
        EVERY.as_secs().to_string(),
        crate::peer::api::PAUSED_RETRY_AFTER
    );
}

/// #389 review: PP pushes each presentation's OWN volume and its global
/// presentation gain once, in the body; SNV keeps the gain with the copy
/// and plays PP's presentation under `pp` with PP's gain (-2 - 6 = -8),
/// never with its own (-3); under `snv` its own presentation plays its own
/// volume + SNV's gain (-1 - 3 = -4). The panels show the own volumes.
#[tokio::test]
async fn a_presentation_plays_under_pp_with_the_gain_pp_pushed() {
    use sp_core::presentation_gain::SETTING_PRESENTATION_GAIN_DB;
    let (snv, pp) = two_nodes(SNV_KEY).await;
    for (node, own, gain) in [(&snv, -1.0, "-3"), (&pp, -2.0, "-6")] {
        sqlx::query(
            "INSERT INTO playlists (id, name, youtube_url, kind) \
             VALUES (7, 'fotky', '', 'presentation')",
        )
        .execute(node.pool())
        .await
        .unwrap();
        let fx = PlaylistFx {
            gain_db: own,
            eq: shaped().eq,
        };
        set_playlist_fx(node.pool(), 7, &fx).await.unwrap();
        set(node.pool(), SETTING_PRESENTATION_GAIN_DB, gain).await;
    }
    let pushed = pushed_playlists(pp.pool()).await.unwrap();
    let fotky = pushed.iter().find(|p| p.name == "fotky").unwrap();
    assert_eq!(
        (fotky.audio_gain_db, fotky.audio_eq.clone()),
        (-2.0, shaped().eq),
        "its own sound, no gain baked in"
    );

    set(snv.pool(), SETTING_AUDIO_FX_PROFILE, "pp").await;
    let Outcome::Sent(status) = push_once(&pp.ex).await else {
        panic!("sent");
    };
    assert!(status.ok, "{:?}", status.error);
    assert_eq!(
        snv.ex.fx.slot(7).read().1.gain_db,
        -8.0,
        "PP's copy plays with PP's gain"
    );
    assert_eq!(
        copy_of(snv.pool(), 7, PROFILE_PP)
            .await
            .unwrap()
            .unwrap()
            .fx
            .gain_db,
        -2.0,
        "the copy is PP's own volume"
    );
    set(snv.pool(), SETTING_AUDIO_FX_PROFILE, "snv").await;
    crate::playback::playlist_fx_profile::sync(snv.pool(), snv.ex.fx)
        .await
        .unwrap();
    assert_eq!(snv.ex.fx.slot(7).read().1.gain_db, -4.0, "SNV's own");
}
