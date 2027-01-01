//! #362: presentations and their items in the store.
//!
//! - A presentation is a playlist row: kind `presentation`, mode `single`
//!   (one item plays, then holds), active (so it has a pipeline and a scene),
//!   no YouTube URL, its scene label `SP-pres<id>` (`ndi_output_name`).
//! - Its items are V47 rows, numbered 0.. by `position` with no gap: an add
//!   goes last, a move renumbers, a removal closes the gap.
//! - #415: an item with a V55 `web_page_id` IS a web page (kind `web`),
//!   whatever its `item_kind` column reads, and one with a V56 `ndi_input_id`
//!   an NDI input (kind `ndi`, `ndi.rs`): [`is_web_page`] and the two SQL
//!   fragments beside it are the only places that say so. Their `videos` rows
//!   name no file, so what opens a file refuses them.

use serde::Serialize;
use sp_core::fit::Place;
use sp_core::ndi_item::NdiItem;
use sp_core::presentation_trim::{Part, Trim, place_name, place_of_name};
use sp_core::presentation_view::{NDI, WEB};
use sp_core::web_page::WebPage;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection, SqliteExecutor, SqlitePool};

use super::PRESENTATION_KIND;
use super::ndi::ndi_of;

/// #415: SQL, true for a video row (its id column named) that is no web
/// page and no NDI input: the ONE rule, spliced where a file is opened or downloaded.
macro_rules! is_a_file {
    ($video_id:literal) => {
        concat!(
            "NOT EXISTS (SELECT 1 FROM presentation_items web WHERE web.video_id = ",
            $video_id,
            " AND (web.web_page_id IS NOT NULL OR web.ndi_input_id IS NOT NULL))"
        )
    };
}
pub(crate) use is_a_file;

/// #415: SQL, the kind of item `i` (`presentation_items i`); V47's CHECK
/// keeps `web` and `ndi` out of the column.
macro_rules! item_kind {
    () => {
        "CASE WHEN i.web_page_id IS NOT NULL THEN 'web' \
         WHEN i.ndi_input_id IS NOT NULL THEN 'ndi' ELSE i.item_kind END"
    };
}
pub(crate) use item_kind;

/// #415: whether `video_id` is a web page: it has no file to open.
pub async fn is_web_page(pool: &SqlitePool, video_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM presentation_items \
         WHERE video_id = ? AND web_page_id IS NOT NULL)",
    )
    .bind(video_id)
    .fetch_one(pool)
    .await
}

/// #415: whether `video_id` is shown as it comes, with no file of its own: a
/// web page or an NDI input.
pub async fn is_live(pool: &SqlitePool, video_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(concat!("SELECT NOT ", is_a_file!("?")))
        .bind(video_id)
        .fetch_one(pool)
        .await
}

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
    /// It can be played: its files are made (a YouTube item before its
    /// download: `false`), a web page while there is a page host.
    pub ready: bool,
    /// Its points (#376): `start_ms` / `end_ms`, `null` = the file's own.
    #[serde(flatten)]
    pub trim: Trim,
    /// Its fade in and out (#376); a picture's is never played.
    pub fade_ms: i64,
    /// #392 gap 2: its own transition INTO it (`null` = the presentation's,
    /// 0 = a cut, else a crossfade of so many ms).
    pub xfade_ms: Option<i64>,
    /// #392 gap 5: a video's end holds its last picture (else black).
    pub end_hold: bool,
    /// #392 gap 3: how its pictures are placed on every output: `fit`,
    /// `fill` or `stretch` ([`stored_place`]).
    pub fit: &'static str,
    /// #415: a web page's settings (`null` for every other item).
    pub web_page: Option<WebPage>,
    /// #415: an NDI input's settings (`null` for every other item).
    pub ndi_input: Option<NdiItem>,
}

/// #392 gap 3: a stored mode (V53 `presentation_items.fit`); a text the API
/// never stores reads as the default whole picture.
fn stored_place(name: &str) -> Place {
    place_of_name(name).unwrap_or(Place::Fit)
}

/// Points as the store keeps them.
type Points = (Option<i64>, Option<i64>);

/// Stored points (written by [`set_trim`], so never negative).
fn trim((start, end): Points) -> Trim {
    let ms = |v: Option<i64>| v.and_then(|v| u64::try_from(v).ok());
    Trim {
        start_ms: ms(start),
        end_ms: ms(end),
    }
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

/// #415: the settings in a row with the columns of `web_pages`.
pub(crate) fn web_page_of(r: &SqliteRow, url: String) -> Result<WebPage, sqlx::Error> {
    Ok(WebPage {
        url,
        width: r.try_get("width")?,
        height: r.try_get("height")?,
        zoom_percent: r.try_get("zoom_percent")?,
        gain_db: r.try_get("gain_db")?,
        keep_loaded: r.try_get("keep_loaded")?,
        css: r.try_get("css")?,
    })
}

/// Presentation `id`'s items, in order.
pub async fn items(pool: &SqlitePool, id: i64) -> Result<Vec<Item>, sqlx::Error> {
    let rows = sqlx::query(concat!(
        "SELECT i.id, i.video_id, i.position, ",
        item_kind!(),
        " AS kind, i.title, i.source_name, \
                v.duration_ms, v.normalized = 1 AS ready, i.start_ms, i.end_ms, i.fade_ms, \
                i.xfade_ms, i.end_hold, i.fit, \
                w.url, w.width, w.height, w.zoom_percent, w.gain_db, w.keep_loaded, w.css, \
                n.source, n.crop_left, n.crop_top, n.crop_right, n.crop_bottom, \
                n.gain_db AS ndi_gain_db, n.vban_stream, n.vban_from, n.vban_port, \
                n.dante \
         FROM presentation_items i JOIN videos v ON v.id = i.video_id \
         LEFT JOIN web_pages w ON w.id = i.web_page_id \
         LEFT JOIN ndi_inputs n ON n.id = i.ndi_input_id \
         WHERE i.playlist_id = ? ORDER BY i.position, i.id",
    ))
    .bind(id)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| {
            let web_page = match r.try_get::<Option<String>, _>("url")? {
                Some(url) => Some(web_page_of(r, url)?),
                None => None,
            };
            let ndi_input = ndi_of(r)?;
            Ok(Item {
                id: r.try_get("id")?,
                video_id: r.try_get("video_id")?,
                position: r.try_get("position")?,
                kind: r.try_get("kind")?,
                title: r.try_get("title")?,
                source_name: r.try_get("source_name")?,
                duration_ms: r.try_get("duration_ms")?,
                ready: match (&web_page, &ndi_input) {
                    (Some(_), _) => crate::web_host::available(),
                    (None, Some(_)) => true,
                    (None, None) => r.try_get("ready")?,
                },
                trim: trim((r.try_get("start_ms")?, r.try_get("end_ms")?)),
                fade_ms: r.try_get("fade_ms")?,
                xfade_ms: r.try_get("xfade_ms")?,
                end_hold: r.try_get("end_hold")?,
                fit: place_name(stored_place(r.try_get("fit")?)),
                web_page,
                ndi_input,
            })
        })
        .collect()
}

/// Add `video_id` as the last item of presentation `id`; the item's id.
pub async fn add_item(
    db: impl SqliteExecutor<'_>,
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
    .fetch_one(db)
    .await
}

/// #415: add a web page titled `title` as the last item of presentation
/// `id`: `(the item's id, its video's id)`. The video row keeps the item
/// like every other one; it is never `normalized` (no file) and its
/// `youtube_id` has no YouTube id's length, so no cached file is ever
/// taken for its own. The column's kind is a photo's, the nearest it knows.
pub async fn add_web_page(
    pool: &SqlitePool,
    id: i64,
    title: &str,
    page: &WebPage,
    now_ms: i64,
) -> Result<(i64, i64), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let page_id: i64 = sqlx::query_scalar(
        "INSERT INTO web_pages (url, width, height, zoom_percent, gain_db, keep_loaded, css) \
         VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(&page.url)
    .bind(page.width)
    .bind(page.height)
    .bind(page.zoom_percent)
    .bind(page.gain_db)
    .bind(page.keep_loaded)
    .bind(&page.css)
    .fetch_one(&mut *tx)
    .await?;
    let video_id: i64 = sqlx::query_scalar(
        "INSERT INTO videos (playlist_id, youtube_id, title, normalized) \
         VALUES (?, ?, ?, 0) RETURNING id",
    )
    .bind(id)
    .bind(format!("web_page_item_{page_id}"))
    .bind(title)
    .fetch_one(&mut *tx)
    .await?;
    let item = add_item(&mut *tx, id, video_id, "image", title, "", now_ms).await?;
    sqlx::query("UPDATE presentation_items SET web_page_id = ? WHERE id = ?")
        .bind(page_id)
        .bind(item)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((item, video_id))
}

/// #415: replace the settings of web page item `item` of presentation `id`
/// (checked by the caller); `false` = no such item, or it is no page.
pub async fn set_web_page(
    pool: &SqlitePool,
    id: i64,
    item: i64,
    page: &WebPage,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE web_pages SET url = ?, width = ?, height = ?, zoom_percent = ?, gain_db = ?, \
         keep_loaded = ?, css = ? WHERE id = \
         (SELECT web_page_id FROM presentation_items WHERE id = ? AND playlist_id = ?)",
    )
    .bind(&page.url)
    .bind(page.width)
    .bind(page.height)
    .bind(page.zoom_percent)
    .bind(page.gain_db)
    .bind(page.keep_loaded)
    .bind(&page.css)
    .bind(item)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// #415: delete the pages and the NDI inputs no item has any more (an item removed, or gone
/// with its playlist).
pub(crate) async fn drop_unused_settings(db: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM web_pages WHERE NOT EXISTS \
         (SELECT 1 FROM presentation_items WHERE web_page_id = web_pages.id)",
    )
    .execute(&mut *db)
    .await?;
    super::ndi::drop_unused(db).await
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

/// An item's row as `part_of` reads it: id, kind, start, end, fade, its own
/// transition (#392 gap 2), its end (gap 5), its placement (gap 3).
type PartRow = (
    i64,
    String,
    Option<i64>,
    Option<i64>,
    i64,
    Option<i64>,
    bool,
    String,
);

/// How a play of `video_id` in presentation `id` goes (#376): the points and
/// the fade of `item`, or with none named (a page opened before they
/// existed) of the first item of that video. A picture has neither. `None` =
/// no such item.
pub async fn part_of(
    pool: &SqlitePool,
    id: i64,
    video_id: i64,
    item: Option<i64>,
) -> Result<Option<Part>, sqlx::Error> {
    let row: Option<PartRow> = sqlx::query_as(concat!(
        "SELECT i.id, ",
        item_kind!(),
        ", i.start_ms, i.end_ms, i.fade_ms, i.xfade_ms, i.end_hold, i.fit \
         FROM presentation_items i \
         WHERE i.playlist_id = ? AND i.video_id = ? AND i.id = COALESCE(?, i.id) \
         ORDER BY i.position, i.id LIMIT 1",
    ))
    .bind(id)
    .bind(video_id)
    .bind(item)
    .fetch_optional(pool)
    .await?;
    let Some((item, kind, start, end, fade, own, end_hold, fit)) = row else {
        return Ok(None);
    };
    // #392 gap 3: the item's mode, a photo's and a video's alike.
    let place = stored_place(&fit);
    // #378: the slideshow decides how long a photo stands and how each item
    // crossfades in; off, a photo stands until the next tap and nothing
    // crossfades.
    let show = super::slideshow::get(pool, id).await?.unwrap_or_default();
    let part = match kind.as_str() {
        // #378: a photo is one picture that stands for its hold; so does a
        // web page or an NDI input (#415: neither has an end of its own).
        "image" | WEB | NDI => Part {
            trim: Trim {
                start_ms: None,
                end_ms: Some(show.photo_ms(super::convert::STILL_MS)),
            },
            fade_ms: 0,
            still: true,
            item: None,
            xfade_ms: 0,
            hold_end: false,
            place,
        },
        _ => Part {
            trim: trim((start, end)),
            fade_ms: fade.max(0) as u64,
            still: false,
            item: None,
            xfade_ms: 0,
            // #392 gap 5: a photo stands until the next tap anyway; a sound's
            // picture is black (one stored before the refusal never holds).
            hold_end: end_hold && kind != "audio",
            place,
        },
    };
    // #392 gap 2: the item's own transition into it, else the presentation's
    // (a photo's under its slideshow time).
    let own = own.map(|ms| ms.max(0) as u64);
    let xfade_ms = show.item_crossfade_ms(own, part.still);
    Ok(Some(Part {
        item: Some(item),
        xfade_ms,
        ..part
    }))
}

/// Item `item` of presentation `id`: its kind and its file's length.
pub async fn kind_and_length(
    pool: &SqlitePool,
    id: i64,
    item: i64,
) -> Result<Option<(String, Option<u64>)>, sqlx::Error> {
    let row: Option<(String, Option<i64>)> = sqlx::query_as(concat!(
        "SELECT ",
        item_kind!(),
        ", v.duration_ms FROM presentation_items i \
         JOIN videos v ON v.id = i.video_id WHERE i.id = ? AND i.playlist_id = ?",
    ))
    .bind(item)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(kind, ms)| (kind, ms.and_then(|ms| u64::try_from(ms).ok()))))
}

/// Store item `item`'s points (checked by the caller); `false` = no such
/// item.
pub async fn set_trim(
    pool: &SqlitePool,
    id: i64,
    item: i64,
    points: Trim,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE presentation_items SET start_ms = ?, end_ms = ? WHERE id = ? AND playlist_id = ?",
    )
    .bind(points.start_ms.map(|ms| ms as i64))
    .bind(points.end_ms.map(|ms| ms as i64))
    .bind(item)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Store item `item`'s fade (checked by the caller); `false` = no such item.
pub async fn set_fade(
    pool: &SqlitePool,
    id: i64,
    item: i64,
    fade_ms: u32,
) -> Result<bool, sqlx::Error> {
    let done =
        sqlx::query("UPDATE presentation_items SET fade_ms = ? WHERE id = ? AND playlist_id = ?")
            .bind(fade_ms)
            .bind(item)
            .bind(id)
            .execute(pool)
            .await?;
    Ok(done.rows_affected() == 1)
}

/// #392 gap 2: store item `item`'s own transition into it (checked by the
/// caller; `None` = the presentation's); `false` = no such item.
pub async fn set_transition(
    pool: &SqlitePool,
    id: i64,
    item: i64,
    xfade_ms: Option<u32>,
) -> Result<bool, sqlx::Error> {
    let done =
        sqlx::query("UPDATE presentation_items SET xfade_ms = ? WHERE id = ? AND playlist_id = ?")
            .bind(xfade_ms)
            .bind(item)
            .bind(id)
            .execute(pool)
            .await?;
    Ok(done.rows_affected() == 1)
}

/// #392 gap 3: store how item `item`'s pictures are placed (checked by the
/// caller: one of `ITEM_PLACES`); `false` = no such item.
pub async fn set_fit(
    pool: &SqlitePool,
    id: i64,
    item: i64,
    place: Place,
) -> Result<bool, sqlx::Error> {
    let done =
        sqlx::query("UPDATE presentation_items SET fit = ? WHERE id = ? AND playlist_id = ?")
            .bind(place_name(place))
            .bind(item)
            .bind(id)
            .execute(pool)
            .await?;
    Ok(done.rows_affected() == 1)
}

/// #392 gap 5: store whether item `item`'s end holds its last picture
/// (checked by the caller: never a photo); `false` = no such item.
pub async fn set_end_hold(
    pool: &SqlitePool,
    id: i64,
    item: i64,
    hold: bool,
) -> Result<bool, sqlx::Error> {
    let done =
        sqlx::query("UPDATE presentation_items SET end_hold = ? WHERE id = ? AND playlist_id = ?")
            .bind(hold)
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
    drop_unused_settings(&mut tx).await?;
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
