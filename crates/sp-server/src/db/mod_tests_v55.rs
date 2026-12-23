//! V55 (#415): `web_pages` and `presentation_items.web_page_id`.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto, column_names};

/// An item made before V55 keeps its row and is no page.
#[tokio::test]
async fn v55_makes_no_item_of_today_a_page() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 54).await;
    for sql in [
        "INSERT INTO playlists (id, name, youtube_url, kind) VALUES (9, 'p', '', 'presentation')",
        "INSERT INTO videos (id, playlist_id, youtube_id) VALUES (5, 9, 'x')",
        "INSERT INTO presentation_items \
         (id, playlist_id, video_id, position, item_kind, title, source_name, added_at_ms) \
         VALUES (3, 9, 5, 0, 'image', 't', 's', 1)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    apply_upto(&pool, 55).await;
    let row: (String, Option<i64>) =
        sqlx::query_as("SELECT item_kind, web_page_id FROM presentation_items WHERE id = 3")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row, ("image".to_string(), None));
    assert_eq!(
        column_names(&pool, "web_pages").await,
        [
            "id",
            "url",
            "width",
            "height",
            "zoom_percent",
            "gain_db",
            "keep_loaded"
        ]
    );
    let latest = crate::db::MIGRATIONS.last().unwrap().0;
    assert!(latest >= 55);
}
