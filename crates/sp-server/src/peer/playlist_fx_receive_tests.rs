//! #355: the receiving route through the real `peer::router`: the guard's
//! contract, the strict body, the match, the store, the live register.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use sp_core::audio_fx::PlaylistFx;
use sp_core::audio_fx_profile::{LocalPlaylist, SETTING_AUDIO_FX_PROFILE};
use sp_core::config::SETTING_PEER_TRANSFERS_PAUSED;
use tower::ServiceExt;

use super::matched;
use crate::db::models_playlist_fx_profiles::{PROFILE_PP, copies, receipt};
use crate::peer::playlist_fx_wire::{PATH, Push, PushedPlaylist};
use crate::peer::rig::{OTHER_KEY, SNV_KEY, TestNode, set};

fn pushed(name: &str, id: Option<&str>, gain: f64) -> PushedPlaylist {
    PushedPlaylist {
        youtube_playlist_id: id.map(str::to_string),
        name: name.to_string(),
        audio_gain_db: gain,
        audio_eq: Vec::new(),
    }
}

fn gain(db: f64) -> PlaylistFx {
    PlaylistFx {
        gain_db: db,
        eq: Vec::new(),
    }
}

async fn put(node: &TestNode, key: Option<&str>, body: &str) -> (StatusCode, String, String) {
    let mut req = Request::builder()
        .method("PUT")
        .uri(PATH)
        .header("content-type", "application/json");
    if let Some(key) = key {
        req = req.header(crate::peer::api::PEER_KEY_HEADER, key);
    }
    let resp = crate::peer::router(node.ex.clone())
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let cache = resp
        .headers()
        .get("cache-control")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string(), cache)
}

const TWO: &str = r#"{"node":"pp","playlists":[
    {"youtube_playlist_id":null,"name":"p1","audio_gain_db":-6,"audio_eq":[]},
    {"youtube_playlist_id":null,"name":"yt90s","audio_gain_db":2,"audio_eq":[]}]}"#;

#[test]
fn a_local_playlist_is_taken_by_its_first_entry_only() {
    let local = [LocalPlaylist {
        id: 1,
        youtube_playlist_id: Some("PLa1".to_string()),
        name: "ytfast".to_string(),
    }];
    let push = Push {
        node: "pp".to_string(),
        presentation_gain_db: 0.0,
        playlists: vec![
            pushed("pp fast", Some("PLa1"), -1.0),
            pushed("ytfast", None, -9.0),
            pushed("other", None, 0.0),
        ],
    };
    let (taken, unmatched) = matched(&push, &local);
    assert_eq!(taken, vec![(1, gain(-1.0))]);
    assert_eq!(unmatched, vec!["ytfast".to_string(), "other".to_string()]);
}

#[tokio::test]
async fn the_guard_answers_404_401_and_503_as_on_every_peer_route() {
    let off = TestNode::start("snv", None).await;
    let (status, _, cache) = put(&off, Some(SNV_KEY), TWO).await;
    assert_eq!(
        (status, cache.as_str()),
        (StatusCode::NOT_FOUND, "no-store")
    );

    let snv = TestNode::start("snv", Some(SNV_KEY)).await;
    assert_eq!(put(&snv, None, TWO).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        put(&snv, Some(OTHER_KEY), TWO).await.0,
        StatusCode::UNAUTHORIZED
    );
    set(snv.pool(), SETTING_PEER_TRANSFERS_PAUSED, "true").await;
    assert_eq!(
        put(&snv, Some(SNV_KEY), TWO).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(
        copies(snv.pool(), PROFILE_PP).await.unwrap().is_empty(),
        "nothing stored"
    );
}

#[tokio::test]
async fn a_refused_body_is_400_and_writes_nothing() {
    let snv = TestNode::start("snv", Some(SNV_KEY)).await;
    let bad = r#"{"node":"pp","playlists":[{"youtube_playlist_id":null,"name":"p1","audio_gain_db":50,"audio_eq":[]}]}"#;
    let (status, text, _) = put(&snv, Some(SNV_KEY), bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(text.starts_with("playlists[0]: "), "{text}");
    assert!(receipt(snv.pool(), PROFILE_PP).await.unwrap().is_none());
}

#[tokio::test]
async fn a_push_is_stored_as_profile_pp_and_plays_only_under_pp() {
    let snv = TestNode::start("snv", Some(SNV_KEY)).await;
    let (status, text, cache) = put(&snv, Some(SNV_KEY), TWO).await;
    assert_eq!((status, cache.as_str()), (StatusCode::OK, "no-store"));
    assert_eq!(text, r#"{"matched":1,"unmatched":["yt90s"]}"#);
    let stored = copies(snv.pool(), PROFILE_PP).await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(
        (stored[0].playlist_id, stored[0].fx.clone()),
        (1, gain(-6.0))
    );
    assert_eq!(stored[0].from_node, "pp");
    let r = receipt(snv.pool(), PROFILE_PP).await.unwrap().unwrap();
    assert_eq!((r.matched, r.unmatched), (1, vec!["yt90s".to_string()]));
    // SNV's own set plays: the register is untouched.
    assert_eq!(snv.ex.fx.slot(1).read().1, PlaylistFx::default());

    set(snv.pool(), SETTING_AUDIO_FX_PROFILE, "pp").await;
    let again = TWO.replace("-6", "-4");
    assert_eq!(put(&snv, Some(SNV_KEY), &again).await.0, StatusCode::OK);
    assert_eq!(
        snv.ex.fx.slot(1).read().1,
        gain(-4.0),
        "pp: the push plays at once"
    );
    assert_eq!(
        snv.ex.fx.slot(2).read().1,
        PlaylistFx::default(),
        "no copy: its own"
    );
}

/// An entry matched by its YouTube playlist id wins over an EARLIER entry
/// that matched the same playlist by name only; the unmatched names keep
/// the push's order.
#[test]
fn an_id_match_wins_over_an_earlier_name_match() {
    let local = [
        LocalPlaylist {
            id: 1,
            youtube_playlist_id: Some("PLa1".to_string()),
            name: "ytfast".to_string(),
        },
        LocalPlaylist {
            id: 2,
            youtube_playlist_id: None,
            name: "ytlive".to_string(),
        },
    ];
    let push = Push {
        node: "pp".to_string(),
        presentation_gain_db: 0.0,
        playlists: vec![
            pushed("nothing", None, 0.0),
            pushed("ytfast", Some("PLother"), -9.0),
            pushed("pp fast", Some("PLa1"), -1.0),
            pushed("ytlive", None, -2.0),
        ],
    };
    let (taken, unmatched) = matched(&push, &local);
    assert_eq!(taken, vec![(1, gain(-1.0)), (2, gain(-2.0))]);
    assert_eq!(unmatched, vec!["nothing".to_string(), "ytfast".to_string()]);
}

/// #230's background hold (SNV's service, up to 4 h) holds heavy work and
/// every other peer route, but not PP's sound: the push is a few hundred
/// bytes and is exactly what a joint event's operator changes during the
/// service. The operator's own pause still refuses it (the test above).
#[tokio::test]
async fn the_background_hold_lets_the_push_through_and_holds_the_rest() {
    let snv = TestNode::start("snv", Some(SNV_KEY)).await;
    let until = crate::peer::wire::now_ms() + 3_600_000;
    set(
        snv.pool(),
        sp_core::background_hold::SETTING_BACKGROUND_HOLD_UNTIL,
        &until.to_string(),
    )
    .await;
    assert!(snv.ex.pause_reason().await.is_some(), "the hold is armed");
    let (status, _, _) = put(&snv, Some(SNV_KEY), TWO).await;
    assert_eq!(status, StatusCode::OK, "the push passes the hold");
    assert_eq!(copies(snv.pool(), PROFILE_PP).await.unwrap().len(), 1);

    let catalog = crate::peer::router(snv.ex.clone())
        .oneshot(
            Request::builder()
                .uri("/api/v1/peer/catalog")
                .header(crate::peer::api::PEER_KEY_HEADER, SNV_KEY)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        catalog.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "every other route is held"
    );
}
