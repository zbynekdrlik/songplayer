//! #355: PP's push over real HTTP to a real SNV node.

use sp_core::audio_fx::{BandKind, EqBand, PlaylistFx};
use sp_core::audio_fx_profile::{FxPushStatus, SETTING_AUDIO_FX_PROFILE};
use sp_core::config::SETTING_PEER_TRANSFERS_PAUSED;

use super::{EVERY, Outcome, RETRY, news, next_after, push_once, pushed_playlists};
use crate::db::models_playlist_fx::set_playlist_fx;
use crate::db::models_playlist_fx_profiles::{PROFILE_PP, copies};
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
async fn a_refused_key_or_a_paused_snv_is_a_failed_push_retried_soon() {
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
