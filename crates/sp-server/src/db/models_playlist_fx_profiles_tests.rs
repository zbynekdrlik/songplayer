//! #355: a profile's copies replace whole, its receipt keeps the names that
//! did not match, the local playlists carry their YouTube playlist id.

use sp_core::audio_fx::{BandKind, EqBand, PlaylistFx};

use super::{PROFILE_PP, copies, copy_of, local_playlists, receipt, replace_profile};

async fn pool() -> sqlx::SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO playlists (id, name, youtube_url, kind) VALUES \
         (1, 'ytfast', 'https://www.youtube.com/playlist?list=PLfast01', 'youtube'), \
         (2, 'ytlive', '', 'custom'), \
         (3, 'SP-test', '', 'test')",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool
}

fn sound(gain_db: f64) -> PlaylistFx {
    PlaylistFx {
        gain_db,
        eq: vec![EqBand {
            kind: BandKind::Peak,
            freq_hz: 2000.0,
            gain_db: -4.0,
            q: 1.2,
            enabled: true,
        }],
    }
}

#[tokio::test]
async fn a_push_replaces_the_profile_whole_and_keeps_its_receipt() {
    let pool = pool().await;
    assert!(copies(&pool, PROFILE_PP).await.unwrap().is_empty());
    assert!(receipt(&pool, PROFILE_PP).await.unwrap().is_none());

    let first = [(1, sound(-3.0)), (2, sound(2.0))];
    replace_profile(
        &pool,
        PROFILE_PP,
        "pp",
        100,
        0.0,
        &first,
        &["yt90s".to_string()],
    )
    .await
    .unwrap();
    let got = copies(&pool, PROFILE_PP).await.unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!((got[0].playlist_id, got[0].fx.clone()), (1, sound(-3.0)));
    assert_eq!(
        (got[1].received_at_ms, got[1].from_node.as_str()),
        (100, "pp")
    );
    let r = receipt(&pool, PROFILE_PP).await.unwrap().unwrap();
    assert_eq!(
        (
            r.from_node.as_str(),
            r.received_at_ms,
            r.matched,
            r.unmatched
        ),
        ("pp", 100, 2, vec!["yt90s".to_string()])
    );

    // The next push names only playlist 2: playlist 1 loses its copy.
    replace_profile(&pool, PROFILE_PP, "pp2", 200, 0.0, &[(2, sound(-1.0))], &[])
        .await
        .unwrap();
    assert!(copy_of(&pool, 1, PROFILE_PP).await.unwrap().is_none());
    let two = copy_of(&pool, 2, PROFILE_PP).await.unwrap().unwrap();
    assert_eq!((two.fx, two.received_at_ms), (sound(-1.0), 200));
    let r = receipt(&pool, PROFILE_PP).await.unwrap().unwrap();
    assert_eq!(
        (
            r.from_node.as_str(),
            r.received_at_ms,
            r.matched,
            r.unmatched.len()
        ),
        ("pp2", 200, 1, 0)
    );
    // Another profile is untouched by it.
    assert!(copies(&pool, "other").await.unwrap().is_empty());
}

#[tokio::test]
async fn a_copy_that_does_not_read_plays_untouched() {
    let pool = pool().await;
    sqlx::query(
        "INSERT INTO playlist_fx_profiles VALUES (1, 'pp', 99.0, '[]', 5, 'pp'), \
         (2, 'pp', 0.0, 'not json', 5, 'pp')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let got = copies(&pool, PROFILE_PP).await.unwrap();
    assert_eq!(got[0].fx, PlaylistFx::default(), "past the limits");
    assert_eq!(got[1].fx, PlaylistFx::default(), "unreadable");
}

#[tokio::test]
async fn the_local_playlists_carry_their_youtube_id_and_leave_the_test_one_out() {
    let pool = pool().await;
    let local = local_playlists(&pool).await.unwrap();
    assert_eq!(local.len(), 2);
    assert_eq!(
        (
            local[0].id,
            local[0].youtube_playlist_id.as_deref(),
            local[0].name.as_str()
        ),
        (1, Some("PLfast01"), "ytfast")
    );
    assert_eq!(
        (local[1].id, local[1].youtube_playlist_id.as_deref()),
        (2, None)
    );
}

/// #389 review: a push's receipt keeps the pushing node's global
/// presentation gain, the next push replaces it; none came = 0 dB.
#[tokio::test]
async fn a_push_keeps_the_pushing_nodes_presentation_gain() {
    use super::pushed_presentation_gain;
    let pool = pool().await;
    assert_eq!(
        pushed_presentation_gain(&pool, PROFILE_PP).await.unwrap(),
        0.0
    );
    replace_profile(&pool, PROFILE_PP, "pp", 100, -6.0, &[(1, sound(-3.0))], &[])
        .await
        .unwrap();
    assert_eq!(
        pushed_presentation_gain(&pool, PROFILE_PP).await.unwrap(),
        -6.0
    );
    replace_profile(&pool, PROFILE_PP, "pp", 200, -2.5, &[], &[])
        .await
        .unwrap();
    assert_eq!(
        pushed_presentation_gain(&pool, PROFILE_PP).await.unwrap(),
        -2.5
    );
    assert_eq!(pushed_presentation_gain(&pool, "other").await.unwrap(), 0.0);
}
