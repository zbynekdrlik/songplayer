//! V51 (#392 gap 2): a presentation item's own transition.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto};

/// An item made before V51 keeps its row with no transition of its own
/// (NULL: it plays the presentation's, as before).
#[tokio::test]
async fn v51_gives_every_item_the_presentations_transition() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 50).await;
    sqlx::query(
        "INSERT INTO playlists (id, name, youtube_url, kind) VALUES (9, 'p', '', 'presentation')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO videos (id, playlist_id, youtube_id) VALUES (5, 9, 'x')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO presentation_items (id, playlist_id, video_id, position, item_kind, title, source_name, added_at_ms) \
         VALUES (3, 9, 5, 0, 'image', 't', 's', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    apply_upto(&pool, 51).await;
    let row: (i64, Option<i64>) =
        sqlx::query_as("SELECT id, xfade_ms FROM presentation_items WHERE id = 3")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row, (3, None));
    let latest = crate::db::MIGRATIONS.last().unwrap().0;
    assert!(latest >= 51);
}
