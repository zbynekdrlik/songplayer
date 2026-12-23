//! Tests of the pages that go live from a presentation (#415).

use super::*;
use crate::presentation::store;
use sp_core::web_page::WebPage;

thread_local! {
    /// What [`available`] says in this test: no server of the tests shows
    /// pages until the test says so.
    pub(crate) static SHOWS_PAGES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

async fn presentation() -> (SqlitePool, i64, Vec<i64>) {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    let id = store::create(&pool, "a").await.unwrap();
    let mut items = Vec::new();
    for n in 0..5 {
        let page = WebPage {
            url: format!("https://p{n}.sk/"),
            keep_loaded: true,
            ..WebPage::default()
        };
        let added = store::add_web_page(&pool, id, "t", &page, n).await;
        items.push(added.unwrap().0);
    }
    (pool, id, items)
}

fn loaded(host: &WebHost) -> Vec<(bool, String)> {
    let pages = host.status().pages;
    pages
        .iter()
        .map(|p| (p.live, p.state.name().to_string()))
        .collect()
}

#[tokio::test]
async fn a_live_page_loads_the_next_one_ahead() {
    let (pool, id, items) = presentation().await;
    let host = WebHost::default();
    let loading = |live| (live, "loading".to_string());
    host.page_live(&pool, id, items[0]).await.unwrap();
    assert_eq!(loaded(&host), [loading(true), loading(false)]);
    host.item_live(&pool, id, items[1]).await;
    assert_eq!(loaded(&host), vec![loading(false); 3], "nothing is live");
    // Three kept pages: no fourth ahead, and none live.
    host.page_live(&pool, id, items[2]).await.unwrap();
    assert_eq!(loaded(&host).len(), 3);
    let full = host.page_live(&pool, id, items[4]).await;
    assert!(matches!(full, Err(LiveError::Full(_))));
    assert_eq!(loaded(&host)[2], loading(true), "the live one stays live");
    let none = host.page_live(&pool, id + 1, items[0]).await;
    assert!(matches!(none, Err(LiveError::NoPage)));
}
