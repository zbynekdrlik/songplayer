//! What the page host reads from the store (#415).

use std::collections::BTreeMap;

use sp_core::web_page::WebPage;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use crate::presentation::store::web_page_of;

/// A page and its `web_pages.id`.
pub type Stored = (i64, WebPage);

/// A row with `w.*`.
fn page(row: &SqliteRow) -> Result<Stored, sqlx::Error> {
    let url = row.try_get("url")?;
    Ok((row.try_get("id")?, web_page_of(row, url)?))
}

/// Every page's settings.
pub async fn all(pool: &SqlitePool) -> Result<BTreeMap<i64, WebPage>, sqlx::Error> {
    let rows = sqlx::query("SELECT w.* FROM web_pages w")
        .fetch_all(pool)
        .await?;
    rows.iter().map(page).collect()
}

/// Whether any item is a page.
pub async fn any(pool: &SqlitePool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM presentation_items WHERE web_page_id IS NOT NULL)",
    )
    .fetch_one(pool)
    .await
}

/// The page of item `item` of presentation `id`; `None` when it is none.
pub async fn of_item(pool: &SqlitePool, id: i64, item: i64) -> Result<Option<Stored>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT w.* FROM presentation_items i JOIN web_pages w ON w.id = i.web_page_id \
         WHERE i.playlist_id = ? AND i.id = ?",
    )
    .bind(id)
    .bind(item)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(page).transpose()
}

/// The first page after item `item` in the order of presentation `id`.
pub async fn after(pool: &SqlitePool, id: i64, item: i64) -> Result<Option<Stored>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT w.* FROM presentation_items i JOIN web_pages w ON w.id = i.web_page_id \
         WHERE i.playlist_id = ?1 AND i.position > \
             (SELECT position FROM presentation_items WHERE playlist_id = ?1 AND id = ?2) \
         ORDER BY i.position LIMIT 1",
    )
    .bind(id)
    .bind(item)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(page).transpose()
}

/// Which item a page is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Of {
    pub page: i64,
    pub presentation: i64,
    pub item: i64,
}

/// Every page's item.
pub async fn items(pool: &SqlitePool) -> Result<Vec<Of>, sqlx::Error> {
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT web_page_id, playlist_id, id FROM presentation_items \
         WHERE web_page_id IS NOT NULL ORDER BY playlist_id, position",
    )
    .fetch_all(pool)
    .await?;
    let of = |(page, presentation, item)| Of {
        page,
        presentation,
        item,
    };
    Ok(rows.into_iter().map(of).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presentation::store;

    #[tokio::test]
    async fn the_pages_are_found_by_their_items_and_order() {
        let pool = crate::db::create_memory_pool().await.unwrap();
        crate::db::run_migrations(&pool).await.unwrap();
        let id = store::create(&pool, "a").await.unwrap();
        assert!(!any(&pool).await.unwrap());
        let other = store::create(&pool, "b").await.unwrap();
        let page = |n: i64| WebPage {
            url: format!("https://p{n}.sk/"),
            keep_loaded: n == 2,
            css: format!("p{n} {{}}"),
            ..WebPage::default()
        };
        let mut items = Vec::new();
        for n in 1..=3 {
            let added = store::add_web_page(&pool, id, "t", &page(n), n).await;
            items.push(added.unwrap().0);
        }
        let foreign = store::add_web_page(&pool, other, "t", &page(4), 4).await;
        let foreign = foreign.unwrap().0;
        assert!(any(&pool).await.unwrap());
        let (two, found) = of_item(&pool, id, items[1]).await.unwrap().unwrap();
        assert_eq!(found, page(2));
        assert_eq!(of_item(&pool, other, items[1]).await.unwrap(), None);
        assert_eq!(all(&pool).await.unwrap()[&two], page(2));
        assert_eq!(all(&pool).await.unwrap().len(), 4);
        let next = after(&pool, id, items[0]).await.unwrap().unwrap();
        assert_eq!(next, (two, page(2)));
        assert_eq!(after(&pool, id, items[2]).await.unwrap(), None);
        assert_eq!(after(&pool, id, foreign).await.unwrap(), None);
        // The order is the presentation's, not the pages' own.
        let order = [items[2], items[0], items[1]];
        assert!(store::reorder(&pool, id, &order).await.unwrap());
        let next = after(&pool, id, items[2]).await.unwrap().unwrap();
        assert_eq!(next.1, page(1));
        let of = super::items(&pool).await.unwrap();
        assert_eq!(of.len(), 4);
        assert!(of.contains(&Of {
            page: two,
            presentation: id,
            item: items[1]
        }));
    }
}
