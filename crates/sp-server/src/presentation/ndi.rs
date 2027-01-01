//! #415: the NDI inputs among a presentation's items (V56 `ndi_inputs`),
//! kept as its web pages are (`store.rs`).

use sp_core::ndi_item::{NdiItem, VbanSound};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection, SqlitePool};

use super::store::add_item;

/// The settings in a row with the columns of `ndi_inputs`, its gain as
/// `ndi_gain_db`; `None` for an item that is no NDI input.
pub(super) fn ndi_of(r: &SqliteRow) -> Result<Option<NdiItem>, sqlx::Error> {
    let Some(source) = r.try_get("source")? else {
        return Ok(None);
    };
    let vban = match r.try_get("vban_stream")? {
        Some(stream) => Some(VbanSound {
            stream,
            from: r.try_get("vban_from")?,
            port: r.try_get("vban_port")?,
        }),
        None => None,
    };
    Ok(Some(NdiItem {
        source,
        crop_left: r.try_get("crop_left")?,
        crop_top: r.try_get("crop_top")?,
        crop_right: r.try_get("crop_right")?,
        crop_bottom: r.try_get("crop_bottom")?,
        gain_db: r.try_get("ndi_gain_db")?,
        vban,
        dante: r.try_get("dante")?,
    }))
}

/// The NDI input `video_id` is, or `None`.
pub async fn ndi_input(pool: &SqlitePool, video_id: i64) -> Result<Option<NdiItem>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT n.source, n.crop_left, n.crop_top, n.crop_right, n.crop_bottom, \
                n.gain_db AS ndi_gain_db, n.vban_stream, n.vban_from, n.vban_port, \
                n.dante \
         FROM presentation_items i JOIN ndi_inputs n ON n.id = i.ndi_input_id \
         WHERE i.video_id = ?",
    )
    .bind(video_id)
    .fetch_optional(pool)
    .await?;
    row.map_or(Ok(None), |r| ndi_of(&r))
}

/// #449: the video of the only item of presentation `id` when that item is a
/// sound that arrives on the network, with no picture of its own.
pub async fn lone_sound(pool: &SqlitePool, id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT i.video_id FROM presentation_items i JOIN ndi_inputs n ON n.id = i.ndi_input_id \
         WHERE i.playlist_id = ?1 AND n.source = '' \
           AND (SELECT COUNT(*) FROM presentation_items WHERE playlist_id = ?1) = 1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Add an NDI input titled `title` as the last item of presentation `id`:
/// `(the item's id, its video's id)`. The rows are as a web page's
/// (`store::add_web_page`).
pub async fn add_ndi(
    pool: &SqlitePool,
    id: i64,
    title: &str,
    input: &NdiItem,
    now_ms: i64,
) -> Result<(i64, i64), sqlx::Error> {
    let vban = input.vban.as_ref();
    let mut tx = pool.begin().await?;
    let input_id: i64 = sqlx::query_scalar(
        "INSERT INTO ndi_inputs \
             (source, crop_left, crop_top, crop_right, crop_bottom, gain_db, \
              vban_stream, vban_from, vban_port, dante) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(&input.source)
    .bind(input.crop_left)
    .bind(input.crop_top)
    .bind(input.crop_right)
    .bind(input.crop_bottom)
    .bind(input.gain_db)
    .bind(vban.map(|v| &v.stream))
    .bind(vban.map(|v| &v.from))
    .bind(vban.map(|v| v.port))
    .bind(input.dante)
    .fetch_one(&mut *tx)
    .await?;
    let video_id: i64 = sqlx::query_scalar(
        "INSERT INTO videos (playlist_id, youtube_id, title, normalized) \
         VALUES (?, ?, ?, 0) RETURNING id",
    )
    .bind(id)
    .bind(format!("ndi_input_item_{input_id}"))
    .bind(title)
    .fetch_one(&mut *tx)
    .await?;
    let item = add_item(&mut *tx, id, video_id, "image", title, "", now_ms).await?;
    sqlx::query("UPDATE presentation_items SET ndi_input_id = ? WHERE id = ?")
        .bind(input_id)
        .bind(item)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((item, video_id))
}

/// Replace the settings of NDI input item `item` of presentation `id`
/// (checked by the caller); `false` = no such item, or it is none.
pub async fn set_ndi(
    pool: &SqlitePool,
    id: i64,
    item: i64,
    input: &NdiItem,
) -> Result<bool, sqlx::Error> {
    let vban = input.vban.as_ref();
    let done = sqlx::query(
        "UPDATE ndi_inputs SET source = ?, crop_left = ?, crop_top = ?, crop_right = ?, \
         crop_bottom = ?, gain_db = ?, vban_stream = ?, vban_from = ?, vban_port = ?, dante = ? \
         WHERE id = \
         (SELECT ndi_input_id FROM presentation_items WHERE id = ? AND playlist_id = ?)",
    )
    .bind(&input.source)
    .bind(input.crop_left)
    .bind(input.crop_top)
    .bind(input.crop_right)
    .bind(input.crop_bottom)
    .bind(input.gain_db)
    .bind(vban.map(|v| &v.stream))
    .bind(vban.map(|v| &v.from))
    .bind(vban.map(|v| v.port))
    .bind(input.dante)
    .bind(item)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Delete the NDI inputs no item has any more.
pub(super) async fn drop_unused(db: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM ndi_inputs WHERE NOT EXISTS \
         (SELECT 1 FROM presentation_items WHERE ndi_input_id = ndi_inputs.id)",
    )
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
#[path = "ndi_tests.rs"]
mod tests;
