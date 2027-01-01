//! V61 (#449): `ndi_inputs`' Dante sound.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto};

/// An input made before V61 keeps the sound it has.
#[tokio::test]
async fn v61_leaves_an_input_of_today_its_own_sound() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 60).await;
    let sql = "INSERT INTO ndi_inputs (source, crop_left, crop_top, crop_right, crop_bottom, \
               gain_db) VALUES ('A (b)', 0, 0, 0, 0, 0)";
    sqlx::query(sql).execute(&pool).await.unwrap();
    apply_upto(&pool, 61).await;
    let dante: bool = sqlx::query_scalar("SELECT dante FROM ndi_inputs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!dante);
}
