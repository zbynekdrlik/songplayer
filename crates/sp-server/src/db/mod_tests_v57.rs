//! V57 (#415): `ndi_inputs`' VBAN sound.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto};

/// An input made before V57 keeps NDI's own sound.
#[tokio::test]
async fn v57_leaves_an_input_of_today_its_own_sound() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 56).await;
    let sql = "INSERT INTO ndi_inputs (source, crop_left, crop_top, crop_right, crop_bottom, \
               gain_db) VALUES ('A (b)', 0, 0, 0, 0, 0)";
    sqlx::query(sql).execute(&pool).await.unwrap();
    apply_upto(&pool, 57).await;
    let row: (String, Option<String>, Option<String>, Option<i64>) =
        sqlx::query_as("SELECT source, vban_stream, vban_from, vban_port FROM ndi_inputs")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row, ("A (b)".to_string(), None, None, None));
    assert!(crate::db::MIGRATIONS.last().unwrap().0 >= 57);
}
