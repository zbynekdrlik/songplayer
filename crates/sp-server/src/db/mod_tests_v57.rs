//! V57 (#415): the two settings leave the table; every other setting stays.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto};

#[tokio::test]
async fn v57_deletes_the_ndi_input_settings_and_keeps_the_rest() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 56).await;
    sqlx::query("DELETE FROM settings")
        .execute(&pool)
        .await
        .unwrap();
    for (key, value) in [
        ("ndi_input_enabled", "true"),
        ("ndi_input_source", "CG-OBS (manual)"),
        ("ndi_input", "kept"),
        ("program_source", "4"),
    ] {
        sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?)")
            .bind(key)
            .bind(value)
            .execute(&pool)
            .await
            .unwrap();
    }
    apply_upto(&pool, 57).await;
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT key, value FROM settings ORDER BY key")
            .fetch_all(&pool)
            .await
            .unwrap();
    let kept = |key: &str, value: &str| (key.to_string(), value.to_string());
    assert_eq!(
        rows,
        [kept("ndi_input", "kept"), kept("program_source", "4")]
    );
}
