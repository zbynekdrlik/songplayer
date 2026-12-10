//! V48 (#376): a presentation item's points.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto};

/// An item made before V48 keeps its row and plays the whole file, with the
/// default 1 s fade.
#[tokio::test]
async fn v48_gives_every_item_no_points_and_the_default_fade() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 47).await;
    for sql in [
        "INSERT INTO playlists (id, name, youtube_url, kind) VALUES (9, 'p', '', 'presentation')",
        "INSERT INTO videos (id, playlist_id, youtube_id) VALUES (1, 9, 'a')",
        "INSERT INTO presentation_items (id, playlist_id, video_id, position, item_kind, title, added_at_ms) \
         VALUES (5, 9, 1, 0, 'video', 't', 1)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    apply_upto(&pool, 48).await;
    let row: (i64, Option<i64>, Option<i64>, i64) =
        sqlx::query_as("SELECT id, start_ms, end_ms, fade_ms FROM presentation_items")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row, (5, None, None, 1000));
}
