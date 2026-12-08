//! V47 (#362): a presentation's items.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto, column_names};

/// The table with its columns; an item's kind is one of four; an item goes
/// with its video and with its playlist.
#[tokio::test]
async fn v47_creates_the_presentation_items() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 46).await;
    apply_upto(&pool, 47).await;
    assert_eq!(
        column_names(&pool, "presentation_items").await,
        [
            "id",
            "playlist_id",
            "video_id",
            "position",
            "item_kind",
            "title",
            "source_name",
            "added_at_ms"
        ]
    );
    sqlx::query(
        "INSERT INTO playlists (id, name, youtube_url, kind) VALUES (9, 'p', '', 'presentation')",
    )
    .execute(&pool)
    .await
    .unwrap();
    for (id, yt) in [(1, "a"), (2, "b")] {
        sqlx::query("INSERT INTO videos (id, playlist_id, youtube_id) VALUES (?, 9, ?)")
            .bind(id)
            .bind(yt)
            .execute(&pool)
            .await
            .unwrap();
    }
    let item = "INSERT INTO presentation_items (playlist_id, video_id, position, item_kind, title, added_at_ms) VALUES (9, ?, ?, ?, 't', 1)";
    for (video, pos, kind) in [(1, 0, "image"), (2, 1, "youtube")] {
        sqlx::query(item)
            .bind(video)
            .bind(pos)
            .bind(kind)
            .execute(&pool)
            .await
            .unwrap();
    }
    assert!(
        sqlx::query(item)
            .bind(1)
            .bind(2)
            .bind("slide")
            .execute(&pool)
            .await
            .is_err(),
        "an unknown kind is refused"
    );
    let count = |pool: sqlx::SqlitePool| async move {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM presentation_items")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    sqlx::query("DELETE FROM videos WHERE id = 2")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(count(pool.clone()).await, 1, "an item goes with its video");
    sqlx::query("DELETE FROM playlists WHERE id = 9")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(count(pool.clone()).await, 0, "and with its playlist");
}
