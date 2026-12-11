//! V49 (#378): a presentation's slideshow columns.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto};

/// A presentation made before V49 keeps its row, with the slideshow off and
/// the owner's times ready (5 s a photo, a 1 s crossfade, no loop).
#[tokio::test]
async fn v49_gives_every_playlist_the_slideshow_off() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 48).await;
    sqlx::query(
        "INSERT INTO playlists (id, name, youtube_url, kind) VALUES (9, 'p', '', 'presentation')",
    )
    .execute(&pool)
    .await
    .unwrap();
    apply_upto(&pool, 49).await;
    let row: (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT id, slideshow, slide_ms, slide_fade_ms, slide_loop FROM playlists WHERE id = 9",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row, (9, 0, 5_000, 1_000, 0));
    let latest = crate::db::MIGRATIONS.last().unwrap().0;
    assert!(latest >= 49);
}
