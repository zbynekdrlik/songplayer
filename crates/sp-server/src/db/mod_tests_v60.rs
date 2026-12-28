//! V60 (#279 P5): the three settings leave the table; every other setting
//! stays, those with a similar name too.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto};

#[tokio::test]
async fn v60_deletes_the_video_path_settings_and_keeps_the_rest() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 59).await;
    sqlx::query("DELETE FROM settings")
        .execute(&pool)
        .await
        .unwrap();
    for (key, value) in [
        ("program_ndi_source", "gpu"),
        ("video_decode", "gpu"),
        ("video_hw_decode", "true"),
        ("max_resolution", "2160"),
        ("program_ndi_gain_db", "-3"),
        ("video_upgrade_enabled", "false"),
    ] {
        sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?)")
            .bind(key)
            .bind(value)
            .execute(&pool)
            .await
            .unwrap();
    }
    apply_upto(&pool, 60).await;
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT key, value FROM settings ORDER BY key")
            .fetch_all(&pool)
            .await
            .unwrap();
    let kept = |key: &str, value: &str| (key.to_string(), value.to_string());
    assert_eq!(
        rows,
        [
            kept("max_resolution", "2160"),
            kept("program_ndi_gain_db", "-3"),
            kept("video_upgrade_enabled", "false"),
        ]
    );
}
