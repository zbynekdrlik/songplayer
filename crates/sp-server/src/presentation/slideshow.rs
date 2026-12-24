//! #378: a presentation's slideshow in the store: its V49 settings on the
//! playlist row, and the item that follows one that ended.

use sp_core::presentation_slideshow::{Slideshow, next_item};
use sqlx::SqlitePool;

use super::PRESENTATION_KIND;

/// Presentation `id`'s slideshow; `None` = no such presentation.
pub async fn get(pool: &SqlitePool, id: i64) -> Result<Option<Slideshow>, sqlx::Error> {
    let row: Option<(bool, i64, i64, bool)> = sqlx::query_as(
        "SELECT slideshow, slide_ms, slide_fade_ms, slide_loop FROM playlists \
         WHERE id = ? AND kind = ?",
    )
    .bind(id)
    .bind(PRESENTATION_KIND)
    .fetch_optional(pool)
    .await?;
    // Stored by `set` alone (checked, so never negative).
    let ms = |v: i64| u64::try_from(v).unwrap_or(0);
    Ok(row.map(|(on, slide, fade, looped)| Slideshow {
        on,
        slide_ms: ms(slide),
        fade_ms: ms(fade),
        looped,
    }))
}

/// Store presentation `id`'s slideshow (checked by the caller); `false` = no
/// such presentation.
pub async fn set(pool: &SqlitePool, id: i64, show: Slideshow) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE playlists SET slideshow = ?, slide_ms = ?, slide_fade_ms = ?, slide_loop = ? \
         WHERE id = ? AND kind = ?",
    )
    .bind(show.on)
    .bind(show.slide_ms as i64)
    .bind(show.fade_ms as i64)
    .bind(show.looped)
    .bind(id)
    .bind(PRESENTATION_KIND)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// What plays after item `item` of presentation `id` ended by itself:
/// `(item, its video)` while the slideshow is on, the next item by position
/// (the first again after the last when it loops; an item whose files are
/// not made yet is passed over). `None` with the slideshow off, after the
/// last item with no loop, or for an item no longer in the set.
pub async fn next_after(
    pool: &SqlitePool,
    id: i64,
    item: i64,
) -> Result<Option<(i64, i64)>, sqlx::Error> {
    let Some(show) = get(pool, id).await? else {
        return Ok(None);
    };
    if !show.on {
        return Ok(None);
    }
    item_after(pool, id, item, show.looped).await
}

/// The item after `item` of presentation `id` that can play, by position:
/// [`next_after`] whatever the slideshow is. #414: after a crash too.
pub async fn item_after(
    pool: &SqlitePool,
    id: i64,
    item: i64,
    looped: bool,
) -> Result<Option<(i64, i64)>, sqlx::Error> {
    // The ended item keeps its place in the order even when it could not
    // play now; the other items that cannot play are left out.
    let rows: Vec<(i64, i64, bool)> = sqlx::query_as(
        "SELECT i.id, i.video_id, \
         CASE WHEN i.web_page_id IS NOT NULL THEN ? \
              ELSE v.normalized = 1 OR i.ndi_input_id IS NOT NULL END \
         FROM presentation_items i JOIN videos v ON v.id = i.video_id \
         WHERE i.playlist_id = ? ORDER BY i.position, i.id",
    )
    .bind(crate::web_host::available())
    .bind(id)
    .fetch_all(pool)
    .await?;
    let order: Vec<i64> = rows
        .iter()
        .filter(|(item_id, _, ready)| *ready || *item_id == item)
        .map(|r| r.0)
        .collect();
    let next = next_item(&order, item, looped);
    Ok(next.and_then(|next| rows.iter().find(|r| r.0 == next).map(|r| (r.0, r.1))))
}

#[cfg(test)]
#[path = "slideshow_tests.rs"]
mod tests;
