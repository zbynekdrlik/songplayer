//! V54 (#410): the deleted remote control's settings leave the table; every
//! other setting stays as it was.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto};

#[tokio::test]
async fn v54_deletes_the_remote_control_settings_and_keeps_the_rest() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 53).await;
    for (key, value) in [
        ("remote_ws_enabled", "true"),
        ("remote_ws_port", "4456"),
        ("remote_ws_password", "example-remote-pass"),
        ("obs_websocket_password", "example-obs-pass"),
        ("remote_ws", "kept"),
        ("program_source", "4"),
    ] {
        sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")
            .bind(key)
            .bind(value)
            .execute(&pool)
            .await
            .unwrap();
    }
    apply_upto(&pool, 54).await;
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, value FROM settings \
         WHERE key IN ('remote_ws_enabled', 'remote_ws_port', 'remote_ws_password', \
                       'obs_websocket_password', 'remote_ws', 'program_source') \
         ORDER BY key",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            (
                "obs_websocket_password".to_string(),
                "example-obs-pass".to_string()
            ),
            ("program_source".to_string(), "4".to_string()),
            ("remote_ws".to_string(), "kept".to_string()),
        ]
    );
    let latest = crate::db::MIGRATIONS.last().unwrap().0;
    assert!(latest >= 54);
}
