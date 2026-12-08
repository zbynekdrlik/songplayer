//! #362: presentations and their items in the store.
//!
//! - A presentation is a playlist row: kind `presentation`, mode `single`
//!   (one item plays, then holds), active (so it has a pipeline and a scene),
//!   no YouTube URL, its scene label `SP-pres<id>` (`ndi_output_name`).
//! - Its items are V47 rows, numbered 0.. by `position` with no gap: an add
//!   goes last, a move renumbers, a removal closes the gap.

use serde::Serialize;
use sqlx::SqlitePool;

use super::PRESENTATION_KIND;

/// A presentation in a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Presentation {
    pub id: i64,
    pub name: String,
    pub items: i64,
}

/// One item, in order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    pub id: i64,
    pub video_id: i64,
    pub position: i64,
    pub kind: String,
    pub title: String,
    pub source_name: String,
    pub duration_ms: Option<i64>,
    /// Its files are made (a YouTube item before its download: `false`).
    pub ready: bool,
}

/// The scene label of presentation `id`.
pub fn scene_label(id: i64) -> String {
    format!("SP-pres{id}")
}

/// Make a presentation named `name`; its id.
pub async fn create(pool: &SqlitePool, name: &str) -> Result<i64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO playlists (name, youtube_url, playback_mode, is_active, kind) \
         VALUES (?, '', 'single', 1, ?) RETURNING id",
    )
    .bind(name)
    .bind(PRESENTATION_KIND)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE playlists SET ndi_output_name = ? WHERE id = ?")
        .bind(scene_label(id))
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(id)
}

/// Every presentation, by id, with how many items it has.
pub async fn list(pool: &SqlitePool) -> Result<Vec<Presentation>, sqlx::Error> {
    let rows: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT p.id, p.name, (SELECT COUNT(*) FROM presentation_items i WHERE i.playlist_id = p.id) \
         FROM playlists p WHERE p.kind = ? ORDER BY p.id",
    )
    .bind(PRESENTATION_KIND)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, items)| Presentation { id, name, items })
        .collect())
}

/// Whether `id` is a presentation.
pub async fn is_presentation(pool: &SqlitePool, id: i64) -> Result<bool, sqlx::Error> {
    let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM playlists WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(kind.as_deref() == Some(PRESENTATION_KIND))
}

/// Presentation `id`'s items, in order.
pub async fn items(pool: &SqlitePool, id: i64) -> Result<Vec<Item>, sqlx::Error> {
    type Row = (i64, i64, i64, String, String, String, Option<i64>, bool);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT i.id, i.video_id, i.position, i.item_kind, i.title, i.source_name, \
                v.duration_ms, v.normalized = 1 \
         FROM presentation_items i JOIN videos v ON v.id = i.video_id \
         WHERE i.playlist_id = ? ORDER BY i.position, i.id",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, video_id, position, kind, title, source_name, duration_ms, ready)| Item {
                id,
                video_id,
                position,
                kind,
                title,
                source_name,
                duration_ms,
                ready,
            },
        )
        .collect())
}

/// Add `video_id` as the last item of presentation `id`; the item's id.
pub async fn add_item(
    pool: &SqlitePool,
    id: i64,
    video_id: i64,
    kind: &str,
    title: &str,
    source_name: &str,
    now_ms: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO presentation_items \
             (playlist_id, video_id, position, item_kind, title, source_name, added_at_ms) \
         VALUES (?1, ?2, (SELECT COUNT(*) FROM presentation_items WHERE playlist_id = ?1), \
                 ?3, ?4, ?5, ?6) RETURNING id",
    )
    .bind(id)
    .bind(video_id)
    .bind(kind)
    .bind(title)
    .bind(source_name)
    .bind(now_ms)
    .fetch_one(pool)
    .await
}

/// Number `order`'s items 0.. in that order (it must name every item of
/// presentation `id` exactly once); `false` = it does not, nothing written.
pub async fn reorder(pool: &SqlitePool, id: i64, order: &[i64]) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let mut have: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM presentation_items WHERE playlist_id = ?")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    let mut wanted = order.to_vec();
    have.sort_unstable();
    wanted.sort_unstable();
    if have != wanted {
        return Ok(false);
    }
    for (position, item) in order.iter().enumerate() {
        sqlx::query("UPDATE presentation_items SET position = ? WHERE id = ?")
            .bind(position as i64)
            .bind(item)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// Rename item `item` of presentation `id`; `false` = no such item.
pub async fn rename(
    pool: &SqlitePool,
    id: i64,
    item: i64,
    title: &str,
) -> Result<bool, sqlx::Error> {
    let done =
        sqlx::query("UPDATE presentation_items SET title = ? WHERE id = ? AND playlist_id = ?")
            .bind(title)
            .bind(item)
            .bind(id)
            .execute(pool)
            .await?;
    Ok(done.rows_affected() == 1)
}

/// Remove item `item` of presentation `id`, closing the gap; its video row
/// goes too once no item points at it any more (the same file or YouTube
/// video added twice is ONE row and two items), its files then with the
/// cache sweep's "no row records it". `false` = no such item.
pub async fn remove(pool: &SqlitePool, id: i64, item: i64) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let found: Option<(i64, i64)> = sqlx::query_as(
        "SELECT video_id, position FROM presentation_items WHERE id = ? AND playlist_id = ?",
    )
    .bind(item)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((video_id, position)) = found else {
        return Ok(false);
    };
    sqlx::query("DELETE FROM presentation_items WHERE id = ?")
        .bind(item)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "DELETE FROM videos WHERE id = ? \
         AND NOT EXISTS (SELECT 1 FROM presentation_items WHERE video_id = ?)",
    )
    .bind(video_id)
    .bind(video_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE presentation_items SET position = position - 1 \
         WHERE playlist_id = ? AND position > ?",
    )
    .bind(id)
    .bind(position)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
