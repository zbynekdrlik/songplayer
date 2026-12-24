//! V56 (#415): `ndi_inputs` and `presentation_items.ndi_input_id`.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto, column_names};

/// An item made before V56 keeps its row and is no NDI input.
#[tokio::test]
async fn v56_makes_no_item_of_today_an_ndi_input() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 55).await;
    for sql in [
        "INSERT INTO playlists (id, name, youtube_url, kind) VALUES (9, 'p', '', 'presentation')",
        "INSERT INTO videos (id, playlist_id, youtube_id) VALUES (5, 9, 'x')",
        "INSERT INTO presentation_items \
         (id, playlist_id, video_id, position, item_kind, title, source_name, added_at_ms) \
         VALUES (3, 9, 5, 0, 'image', 't', 's', 1)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    apply_upto(&pool, 56).await;
    let row: (String, Option<i64>) =
        sqlx::query_as("SELECT item_kind, ndi_input_id FROM presentation_items WHERE id = 3")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row, ("image".to_string(), None));
    assert_eq!(
        column_names(&pool, "ndi_inputs").await,
        [
            "id",
            "source",
            "crop_left",
            "crop_top",
            "crop_right",
            "crop_bottom",
            "gain_db"
        ]
    );
    let latest = crate::db::MIGRATIONS.last().unwrap().0;
    assert!(latest >= 56);
}
