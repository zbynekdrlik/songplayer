//! V58 (#415): `web_pages.css`.

use crate::db::create_memory_pool;
use crate::db::test_helpers::{apply_first_n, apply_upto};

#[tokio::test]
async fn v58_leaves_a_page_of_today_without_css() {
    let pool = create_memory_pool().await.unwrap();
    apply_first_n(&pool, 57).await;
    let sql = "INSERT INTO web_pages (url, width, height, zoom_percent, gain_db, keep_loaded) \
               VALUES ('https://a.sk/', 1920, 1080, 100, 0, 0)";
    sqlx::query(sql).execute(&pool).await.unwrap();
    apply_upto(&pool, 58).await;
    let row: (String, String) = sqlx::query_as("SELECT url, css FROM web_pages")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row, ("https://a.sk/".to_string(), String::new()));
    assert!(crate::db::MIGRATIONS.last().unwrap().0 >= 58);
}
