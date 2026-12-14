//! V50 (#389 review): a push's receipt keeps the pushing node's global
//! presentation gain.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto};

/// A receipt stored before V50 keeps its row and reads 0 dB.
#[tokio::test]
async fn v50_gives_every_receipt_no_presentation_gain() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 49).await;
    sqlx::query(
        "INSERT INTO playlist_fx_receipts (profile, from_node, received_at_ms, matched, unmatched) \
         VALUES ('pp', 'pp', 7, 2, '[]')",
    )
    .execute(&pool)
    .await
    .unwrap();
    apply_upto(&pool, 50).await;
    let row: (String, i64, f64) = sqlx::query_as(
        "SELECT from_node, received_at_ms, presentation_gain_db FROM playlist_fx_receipts",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row, ("pp".to_string(), 7, 0.0));
    let latest = crate::db::MIGRATIONS.last().unwrap().0;
    assert!(latest >= 50);
}
