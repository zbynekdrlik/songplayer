//! V46 (#355): another node's copy of each playlist's sound + its receipt.

use super::test_helpers::{apply_first_n, apply_upto, column_names};
use super::*;

/// The two tables with their columns; one copy per playlist and profile,
/// gone with its playlist; one receipt per profile.
#[tokio::test]
async fn v46_creates_the_profile_copies_and_their_receipts() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 45).await;
    apply_upto(&pool, 46).await;
    assert_eq!(
        column_names(&pool, "playlist_fx_profiles").await,
        [
            "playlist_id",
            "profile",
            "audio_gain_db",
            "audio_eq",
            "received_at_ms",
            "from_node"
        ]
    );
    assert_eq!(
        column_names(&pool, "playlist_fx_receipts").await,
        [
            "profile",
            "from_node",
            "received_at_ms",
            "matched",
            "unmatched"
        ]
    );
    sqlx::query("INSERT INTO playlists (id, name, youtube_url) VALUES (7, 'ytfast', 'u')")
        .execute(&pool)
        .await
        .unwrap();
    let copy = "INSERT INTO playlist_fx_profiles VALUES (7, 'pp', -3.0, '[]', 5, 'pp')";
    sqlx::query(copy).execute(&pool).await.unwrap();
    assert!(
        sqlx::query(copy).execute(&pool).await.is_err(),
        "one copy per playlist and profile"
    );
    sqlx::query("DELETE FROM playlists WHERE id = 7")
        .execute(&pool)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM playlist_fx_profiles")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "a deleted playlist takes its copy with it");
    sqlx::query("INSERT INTO playlist_fx_receipts (profile, from_node, received_at_ms, matched) VALUES ('pp', 'pp', 5, 1)")
        .execute(&pool)
        .await
        .unwrap();
    let unmatched: String =
        sqlx::query_scalar("SELECT unmatched FROM playlist_fx_receipts WHERE profile = 'pp'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(unmatched, "[]");
    let latest = MIGRATIONS.last().unwrap().0;
    assert!(latest >= 46, "{latest}");
}
