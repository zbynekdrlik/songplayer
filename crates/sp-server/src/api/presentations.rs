//! #362: `/api/v1/presentations` — the presentation editor's API.
//!
//! - `GET /api/v1/presentations` → `[{id, name, items}]`.
//! - `POST /api/v1/presentations` `{name}` (1..=200 characters) → 201
//!   `{id}`; the engine is told to make its pipeline.
//! - `GET /api/v1/presentations/{id}` → `{id, name, items: [Item]}`, items in
//!   order (`ready` = its files are made), `imports` = the uploads being
//!   turned into items `{upload_id, name, state: waiting | importing |
//!   failed, error?}`.
//! - `POST …/{id}/uploads` `{name, size}` → `{upload_id, chunk_size, parts}`;
//!   `PUT …/{id}/uploads/{uid}/{n}` the part's bytes (≤ 8 MiB) → 204;
//!   `POST …/{id}/uploads/{uid}/done` `{sha256?}` → 202: the import runs in
//!   the background (ffmpeg can take longer than Cloudflare's 100 s) and
//!   its item appears in `GET …/{id}`; a failed import stays listed there.
//! - `POST …/{id}/youtube` `{url}` → 201 `{item_id, video_id, title}`: the
//!   video imported like `POST /api/v1/videos/import` (the download worker
//!   takes it), its item last.
//! - `PUT …/{id}/order` `{items: [item ids]}` → 204 (every item once, else
//!   400); `PATCH …/{id}/items/{item}` `{title}` → 204;
//!   `DELETE …/{id}/items/{item}` → 204.
//! - `PUT …/{id}/items/{item}/trim` `{start_ms, end_ms}` (`null` or left out
//!   = the file's own; both replaced) → 204 (#376): 400 for a picture, for a
//!   length not known yet, for a start not before the end or a point outside
//!   the length. Applied at the item's next play, never to one playing.
//! - `PUT …/{id}/items/{item}/fade` `{fade_ms}` (0..=10000, 0 = none) → 204:
//!   how long it fades in and out; 400 for a picture or a longer one.
//! - `PUT …/{id}/items/{item}/transition` `{xfade_ms}` (#392 gap 2: `null`
//!   or left out = the presentation's, 0 = a cut, up to 5000 = a crossfade)
//!   → 204: the switch INTO the item, a photo's too; 400 past 5 s.
//! - `PUT …/{id}/items/{item}/end` `{hold}` (#392 gap 5) → 204: at its
//!   natural end the video pauses on its last picture (`true`) or goes
//!   black (`false`, the default); 400 for a picture (it stands anyway).
//! - `PUT …/{id}/items/{item}/fit` `{fit}` (#392 gap 3: `fit` | `fill` |
//!   `stretch`) → 204: how the item's pictures are placed on every output,
//!   a photo's and a video's alike; 400 with the Slovak refusal for any
//!   other text. Applied from the item's next start (a tap, the slideshow's
//!   advance, Previous): a picture on the wall, a paused or a looping item
//!   keeps its mode until then, as a trim does.
//! - `POST …/{id}/web-pages`, `PUT …/{id}/items/{item}/web-page`: a web page
//!   as an item (#415, `presentations_web.rs`); `…/ndi-inputs`,
//!   `…/ndi-input`: a computer over NDI (`presentations_ndi.rs`).
//! - Playing an item is the existing `POST /api/v1/playlists/{id}/play-video`
//!   (a presentation's video belongs to it and is normalized); pause and
//!   seek are the Player's.
//!
//! 404 for an id that is no presentation; bodies are typed structs read from
//! bytes (unknown fields refused), never `serde_json::Value`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sp_core::presentation_trim::{MAX_FADE_MS, Trim};
use sp_core::presentation_view::{has_thumb, stands};
use tracing::{error, info, warn};

use crate::presentation::import::{ContainedFfmpeg, import};
use crate::presentation::pending;
use crate::presentation::store;
use crate::presentation::thumb;
use crate::presentation::upload::{CHUNK, Finished, Uploads, parts};
use crate::{AppState, EngineCommand};

/// The uploads in progress (one per process, under `<data dir>/uploads`).
fn uploads(state: &AppState) -> &'static Uploads {
    static UPLOADS: OnceLock<Uploads> = OnceLock::new();
    UPLOADS.get_or_init(|| {
        let data = state
            .cache_dir
            .parent()
            .unwrap_or(state.cache_dir.as_path());
        let up = Uploads::new(data.join("uploads"));
        // A restart forgets its uploads: what an earlier process left (part
        // files, an import's temps) is an orphan.
        let parts = up.clear_orphans();
        let temps = clear_import_temps(&state.cache_dir);
        info!(
            parts,
            temps, "presentation: an earlier run's uploads and import temps removed"
        );
        up
    })
}

/// Delete the `pres-*.importing-*` temps an import that never ended left in
/// the cache; how many went.
fn clear_import_temps(cache_dir: &std::path::Path) -> usize {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("pres-") && name.contains(".importing-")
        })
        .filter(|e| std::fs::remove_file(e.path()).is_ok())
        .count()
}

/// An upload being turned into an item, by upload id.
#[derive(Debug, Clone, Serialize)]
pub struct ImportState {
    pub upload_id: String,
    pub presentation_id: i64,
    pub name: String,
    /// `waiting` (behind another import, or for the memory floor) |
    /// `importing` | `failed`.
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// When it failed: a failure is listed [`FAILED_KEPT`], then dropped.
    #[serde(skip)]
    pub failed_at: Option<Instant>,
    /// When its upload was sent whole (ms; #384: an upload kept across a
    /// restart lists before the next process's, whose numbers start at 1).
    #[serde(skip)]
    pub order_ms: i64,
}

/// How long a failed import stays listed.
pub const FAILED_KEPT: std::time::Duration = std::time::Duration::from_secs(600);

fn imports() -> &'static Mutex<HashMap<String, ImportState>> {
    static IMPORTS: OnceLock<Mutex<HashMap<String, ImportState>>> = OnceLock::new();
    IMPORTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn imports_of(id: i64, now: Instant) -> Vec<ImportState> {
    let mut all = imports().lock().unwrap_or_else(|p| p.into_inner());
    all.retain(|_, i| {
        i.failed_at
            .is_none_or(|at| now.saturating_duration_since(at) < FAILED_KEPT)
    });
    let mut list: Vec<ImportState> = all
        .values()
        .filter(|i| i.presentation_id == id)
        .cloned()
        .collect();
    list.sort_by(|a, b| {
        (a.order_ms, sent_order(&a.upload_id)).cmp(&(b.order_ms, sent_order(&b.upload_id)))
    });
    list
}

/// An upload's place in the order it was sent: `u<pid>-<n>` by its number
/// `n` (counted up per start), never by its text, where `-10` sorts before
/// `-4`. An id of another shape sorts after, by its text.
fn sent_order(uid: &str) -> (u64, &str) {
    let n = uid.rsplit_once('-').and_then(|(_, n)| n.parse().ok());
    (n.unwrap_or(u64::MAX), uid)
}

pub(super) fn parse<T: for<'de> Deserialize<'de>>(body: &Bytes) -> Result<T, Box<Response>> {
    serde_json::from_slice(body)
        .map_err(|e| Box::new((StatusCode::BAD_REQUEST, format!("body: {e}")).into_response()))
}

/// Whether `text` can name a presentation or an item.
fn is_title(text: &str) -> bool {
    (1..=200).contains(&text.chars().count()) && !text.chars().any(char::is_control)
}

const BAD_TITLE: &str = "the title must be 1 to 200 characters";

pub(super) fn store_error(e: sqlx::Error) -> Response {
    error!(%e, "presentations: the store failed");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

/// 404 unless `id` is a presentation.
async fn presentation(state: &AppState, id: i64) -> Result<(), Box<Response>> {
    match store::is_presentation(&state.pool, id).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(Box::new(
            (StatusCode::NOT_FOUND, "no such presentation").into_response(),
        )),
        Err(e) => Err(Box::new(store_error(e))),
    }
}

pub async fn list(State(state): State<AppState>) -> Response {
    match store::list(&state.pool).await {
        Ok(all) => Json(all).into_response(),
        Err(e) => store_error(e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateBody {
    pub name: String,
}

#[derive(Serialize)]
pub struct Created {
    pub id: i64,
}

pub async fn create(State(state): State<AppState>, body: Bytes) -> Response {
    let body: CreateBody = match parse(&body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    let name = body.name.trim();
    if !is_title(name) {
        return (
            StatusCode::BAD_REQUEST,
            "the name must be 1 to 200 characters",
        )
            .into_response();
    }
    let taken: Result<i64, _> = sqlx::query_scalar("SELECT COUNT(*) FROM playlists WHERE name = ?")
        .bind(name)
        .fetch_one(&state.pool)
        .await;
    match taken {
        Ok(0) => {}
        Ok(_) => return (StatusCode::CONFLICT, "a playlist of that name exists").into_response(),
        Err(e) => return store_error(e),
    }
    let id = match store::create(&state.pool, name).await {
        Ok(id) => id,
        Err(e) => return store_error(e),
    };
    info!(id, name, "presentation: made");
    if let Err(e) = state
        .engine_tx
        .send(EngineCommand::EnsurePipeline { playlist_id: id })
        .await
    {
        warn!(%e, "presentation: the engine is not listening");
    }
    (StatusCode::CREATED, Json(Created { id })).into_response()
}

#[derive(Serialize)]
pub struct PresentationView {
    pub id: i64,
    pub name: String,
    pub items: Vec<store::Item>,
    pub imports: Vec<ImportState>,
    /// #378: its slideshow.
    pub slideshow: sp_core::presentation_slideshow::Slideshow,
    /// #415: this server can show web pages; without it the page offers none.
    pub web_host: bool,
}

pub async fn get(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    if let Err(r) = presentation(&state, id).await {
        return *r;
    }
    let name: Result<String, _> = sqlx::query_scalar("SELECT name FROM playlists WHERE id = ?")
        .bind(id)
        .fetch_one(&state.pool)
        .await;
    let show = crate::presentation::slideshow::get(&state.pool, id).await;
    match (name, store::items(&state.pool, id).await, show) {
        (Ok(name), Ok(items), Ok(show)) => Json(PresentationView {
            id,
            name,
            items,
            imports: imports_of(id, Instant::now()),
            slideshow: show.unwrap_or_default(),
            web_host: crate::web_host::available(),
        })
        .into_response(),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => store_error(e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartBody {
    pub name: String,
    pub size: u64,
}

#[derive(Serialize)]
pub struct Started {
    pub upload_id: String,
    pub chunk_size: u64,
    pub parts: u64,
}

pub async fn upload_start(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    body: Bytes,
) -> Response {
    if let Err(r) = presentation(&state, id).await {
        return *r;
    }
    let body: StartBody = match parse(&body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    let up = uploads(&state);
    up.sweep(Instant::now());
    match up.start(id, &body.name, body.size, Instant::now()) {
        Ok(upload_id) => {
            info!(id, %upload_id, name = %body.name, size = body.size, "presentation: an upload starts");
            Json(Started {
                upload_id,
                chunk_size: CHUNK,
                parts: parts(body.size),
            })
            .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

pub async fn upload_part(
    State(state): State<AppState>,
    Path((id, uid, n)): Path<(i64, String, u64)>,
    body: Bytes,
) -> Response {
    if let Err(r) = presentation(&state, id).await {
        return *r;
    }
    let up = uploads(&state);
    let written =
        tokio::task::spawn_blocking(move || up.put(id, &uid, n, &body, Instant::now())).await;
    let Ok(written) = written else {
        error!("presentation: the part writer died");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match written {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(crate::presentation::upload::UploadError::Unknown) => {
            (StatusCode::NOT_FOUND, "no such upload").into_response()
        }
        Err(crate::presentation::upload::UploadError::Io(e)) => {
            error!(%e, "presentation: writing a part failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoneBody {
    /// Optional: the browser sends none (`upload.rs`).
    #[serde(default)]
    pub sha256: Option<String>,
}

pub async fn upload_done(
    State(state): State<AppState>,
    Path((id, uid)): Path<(i64, String)>,
    body: Bytes,
) -> Response {
    if let Err(r) = presentation(&state, id).await {
        return *r;
    }
    let body: DoneBody = match parse(&body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    let finished = match uploads(&state)
        .finish(id, &uid, body.sha256.as_deref())
        .await
    {
        Ok(f) => f,
        Err(crate::presentation::upload::UploadError::Unknown) => {
            return (StatusCode::NOT_FOUND, "no such upload").into_response();
        }
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    let ffmpeg = match state.tool_paths.read().await.as_ref() {
        Some(t) => Arc::new(ContainedFfmpeg(t.ffmpeg.clone())),
        None => {
            let _ = std::fs::remove_file(&finished.path);
            return (StatusCode::SERVICE_UNAVAILABLE, "ffmpeg not ready yet").into_response();
        }
    };
    // #384: kept on disk until its import made the item, so a restart
    // imports it after all.
    let order_ms = chrono::Utc::now().timestamp_millis();
    let dir = uploads(&state).dir().to_path_buf();
    let finished = match pending::keep(&dir, id, &uid, finished, order_ms) {
        Ok(kept) => kept,
        Err(e) => {
            error!(id, %uid, %e, "presentation: the finished upload could not be kept");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    list_waiting(id, &uid, &finished.name, order_ms);
    tokio::spawn(async move { run_import(state, id, uid, finished, ffmpeg).await });
    StatusCode::ACCEPTED.into_response()
}

/// List an upload as waiting for its import.
fn list_waiting(id: i64, uid: &str, name: &str, order_ms: i64) {
    imports().lock().unwrap_or_else(|p| p.into_inner()).insert(
        uid.to_string(),
        ImportState {
            upload_id: uid.to_string(),
            presentation_id: id,
            name: name.to_string(),
            state: "waiting",
            error: None,
            failed_at: None,
            order_ms,
        },
    );
}

/// #384: import what an earlier process left (uploads sent whole, not yet
/// imported), once the tools are ready, one after another in the order they
/// were sent; one whose presentation is gone is dropped.
#[cfg_attr(test, mutants::skip)] // glue: waits for the tools, then `run_import` (the order: `pending::left`, tested)
pub fn spawn_resume(state: AppState) {
    tokio::spawn(async move {
        let ffmpeg = loop {
            if let Some(t) = state.tool_paths.read().await.as_ref() {
                break Arc::new(ContainedFfmpeg(t.ffmpeg.clone()));
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        };
        let dir = uploads(&state).dir().to_path_buf();
        let mut resumed = Vec::new();
        for kept in pending::left(&dir) {
            if presentation(&state, kept.presentation_id).await.is_err() {
                warn!(id = kept.presentation_id, uid = %kept.uid, "presentation: a kept upload's presentation is gone, dropped");
                pending::forget(&dir, &kept.uid);
                continue;
            }
            list_waiting(
                kept.presentation_id,
                &kept.uid,
                &kept.finished.name,
                kept.order_ms,
            );
            resumed.push(kept);
        }
        if resumed.is_empty() {
            return;
        }
        info!(
            count = resumed.len(),
            "presentation: imports an earlier run left are resumed"
        );
        for kept in resumed {
            run_import(
                state.clone(),
                kept.presentation_id,
                kept.uid,
                kept.finished,
                ffmpeg.clone(),
            )
            .await;
        }
    });
}

/// One import at a time, process-wide: an import's ffmpeg is a heavy child
/// next to live playback, and one at a time also keeps two imports of one
/// file from racing (`presentation::import`).
static ONE_IMPORT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg_attr(test, mutants::skip)] // glue over `presentation::import::import` (tested)
async fn run_import(
    state: AppState,
    id: i64,
    uid: String,
    finished: Finished,
    ffmpeg: Arc<ContainedFfmpeg>,
) {
    let _one = ONE_IMPORT.lock().await;
    // An operator waits for this, so it never queues behind background heavy
    // work (a stem separation of a 2 h video holds the heavy slot for an
    // hour): one import at a time, the memory floor checked here, its ffmpeg
    // in the heavy children's containment (CPU cap, affinity, BELOW_NORMAL).
    crate::lyrics::heavy_slot::refresh_containment(&state.pool).await;
    let floor = crate::lyrics::heavy_slot::IMPORT_MIN_FREE_BYTES;
    let low = crate::lyrics::heavy_slot::wait_for_memory_floor("presentation import", floor).await;
    if low > 0 {
        info!(id, %uid, low, "presentation: memory headroom back, the import runs");
    }
    if let Some(s) = imports()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get_mut(&uid)
    {
        s.state = "importing";
    }
    let now = chrono::Utc::now().timestamp_millis();
    let done = import(
        &state.pool,
        &state.cache_dir,
        id,
        &finished,
        ffmpeg.as_ref(),
        ffmpeg.as_ref(),
        now,
    )
    .await;
    // The import deleted the file: its record goes too (#384).
    pending::forget(uploads(&state).dir(), &uid);
    let mut all = imports().lock().unwrap_or_else(|p| p.into_inner());
    match done {
        Ok(item) => {
            all.remove(&uid);
            info!(id, item_id = item.item_id, "presentation: imported");
        }
        Err(e) => {
            warn!(id, %uid, %e, "presentation: the import failed");
            if let Some(s) = all.get_mut(&uid) {
                s.state = "failed";
                s.error = Some(e.to_string());
                s.failed_at = Some(Instant::now());
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct YoutubeBody {
    pub url: String,
}

#[derive(Serialize)]
pub struct YoutubeAdded {
    pub item_id: i64,
    pub video_id: i64,
    pub title: String,
}

pub async fn add_youtube(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    body: Bytes,
) -> Response {
    if let Err(r) = presentation(&state, id).await {
        return *r;
    }
    let body: YoutubeBody = match parse(&body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    let imported = match crate::api::routes_import::import_video_core(&state, &body.url, id).await {
        Ok(v) => v,
        Err((status, msg)) => return (status, msg).into_response(),
    };
    let now = chrono::Utc::now().timestamp_millis();
    let item = store::add_item(
        &state.pool,
        id,
        imported.video_id,
        "youtube",
        &imported.title,
        &body.url,
        now,
    )
    .await;
    match item {
        Ok(item_id) => {
            info!(
                id,
                item_id,
                video_id = imported.video_id,
                "presentation: a YouTube item"
            );
            (
                StatusCode::CREATED,
                Json(YoutubeAdded {
                    item_id,
                    video_id: imported.video_id,
                    title: imported.title,
                }),
            )
                .into_response()
        }
        Err(e) => store_error(e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderBody {
    pub items: Vec<i64>,
}

pub async fn reorder(State(state): State<AppState>, Path(id): Path<i64>, body: Bytes) -> Response {
    if let Err(r) = presentation(&state, id).await {
        return *r;
    }
    let body: OrderBody = match parse(&body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    match store::reorder(&state.pool, id, &body.items).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => (
            StatusCode::BAD_REQUEST,
            "the order must name every item once",
        )
            .into_response(),
        Err(e) => store_error(e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameBody {
    pub title: String,
}

pub async fn rename(
    State(state): State<AppState>,
    Path((id, item)): Path<(i64, i64)>,
    body: Bytes,
) -> Response {
    let body: RenameBody = match parse(&body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    let title = body.title.trim();
    if !is_title(title) {
        return (StatusCode::BAD_REQUEST, BAD_TITLE).into_response();
    }
    match store::rename(&state.pool, id, item, body.title.trim()).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, "no such item").into_response(),
        Err(e) => store_error(e),
    }
}

pub async fn set_trim(
    State(state): State<AppState>,
    Path((id, item)): Path<(i64, i64)>,
    body: Bytes,
) -> Response {
    let asked: Trim = match parse(&body) {
        Ok(t) => t,
        Err(r) => return *r,
    };
    let (kind, length_ms) = match store::kind_and_length(&state.pool, id, item).await {
        Ok(Some(found)) => found,
        Ok(None) => return (StatusCode::NOT_FOUND, "no such item").into_response(),
        Err(e) => return store_error(e),
    };
    if stands(&kind) {
        return (StatusCode::BAD_REQUEST, "a picture has no start or end").into_response();
    }
    let points = match asked.checked(length_ms) {
        Ok(points) => points,
        Err(why) => return (StatusCode::BAD_REQUEST, why.text()).into_response(),
    };
    match store::set_trim(&state.pool, id, item, points).await {
        Ok(true) => {
            info!(id, item, ?points, "presentation: an item's points set");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, "no such item").into_response(),
        Err(e) => store_error(e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FadeBody {
    pub fade_ms: u32,
}

pub async fn set_fade(
    State(state): State<AppState>,
    Path((id, item)): Path<(i64, i64)>,
    body: Bytes,
) -> Response {
    let FadeBody { fade_ms } = match parse(&body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    if u64::from(fade_ms) > MAX_FADE_MS {
        return (StatusCode::BAD_REQUEST, "the fade is 10 s at most").into_response();
    }
    match store::kind_and_length(&state.pool, id, item).await {
        Ok(Some((kind, _))) if stands(&kind) => {
            return (StatusCode::BAD_REQUEST, "a picture has no fade").into_response();
        }
        Ok(_) => {}
        Err(e) => return store_error(e),
    }
    match store::set_fade(&state.pool, id, item, fade_ms).await {
        Ok(true) => {
            info!(id, item, fade_ms, "presentation: an item's fade set");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, "no such item").into_response(),
        Err(e) => store_error(e),
    }
}

/// #392 gap 2: an item's own transition into it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransitionBody {
    pub xfade_ms: Option<u32>,
}

pub async fn set_transition(
    State(state): State<AppState>,
    Path((id, item)): Path<(i64, i64)>,
    body: Bytes,
) -> Response {
    use sp_core::presentation_slideshow::MAX_SLIDE_FADE_MS;
    let TransitionBody { xfade_ms } = match parse(&body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    if xfade_ms.is_some_and(|ms| u64::from(ms) > MAX_SLIDE_FADE_MS) {
        return (StatusCode::BAD_REQUEST, "the transition is 5 s at most").into_response();
    }
    match store::set_transition(&state.pool, id, item, xfade_ms).await {
        Ok(true) => {
            info!(
                id,
                item,
                ?xfade_ms,
                "presentation: an item's transition set"
            );
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, "no such item").into_response(),
        Err(e) => store_error(e),
    }
}

/// #392 gap 5: a video item's end.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndBody {
    pub hold: bool,
}

pub async fn set_end(
    State(state): State<AppState>,
    Path((id, item)): Path<(i64, i64)>,
    body: Bytes,
) -> Response {
    let EndBody { hold } = match parse(&body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    match store::kind_and_length(&state.pool, id, item).await {
        Ok(Some((kind, _))) if stands(&kind) => {
            return (
                StatusCode::BAD_REQUEST,
                "a picture stands until the next tap",
            )
                .into_response();
        }
        // #392 gap 5 review: a sound's picture is black, nothing to hold.
        Ok(Some((kind, _))) if kind == "audio" => {
            return (StatusCode::BAD_REQUEST, "a sound has no picture to hold").into_response();
        }
        Ok(_) => {}
        Err(e) => return store_error(e),
    }
    match store::set_end_hold(&state.pool, id, item, hold).await {
        Ok(true) => {
            info!(id, item, hold, "presentation: an item's end set");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, "no such item").into_response(),
        Err(e) => store_error(e),
    }
}

/// #392 gap 3: an item's placement mode.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FitBody {
    pub fit: String,
}

pub async fn set_fit(
    State(state): State<AppState>,
    Path((id, item)): Path<(i64, i64)>,
    body: Bytes,
) -> Response {
    use sp_core::presentation_trim::{PLACE_REFUSAL, place_of_name};
    let FitBody { fit } = match parse(&body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    let Some(place) = place_of_name(&fit) else {
        return (StatusCode::BAD_REQUEST, PLACE_REFUSAL).into_response();
    };
    match store::set_fit(&state.pool, id, item, place).await {
        Ok(true) => {
            let fit = sp_core::presentation_trim::place_name(place);
            info!(id, item, fit, "presentation: an item's placement set");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, "no such item").into_response(),
        Err(e) => store_error(e),
    }
}

pub async fn remove(State(state): State<AppState>, Path((id, item)): Path<(i64, i64)>) -> Response {
    let video: Option<i64> = sqlx::query_scalar(
        "SELECT video_id FROM presentation_items WHERE id = ? AND playlist_id = ?",
    )
    .bind(item)
    .bind(id)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();
    match store::remove(&state.pool, id, item).await {
        Ok(true) => {
            if let Some(video_id) = video
                && !video_row_exists(&state, video_id).await
            {
                // `false` (WARNed inside) = the file stays: the next start's
                // sweep takes it once its row is gone.
                let deleted = thumb::forget(&thumbs_dir(&state), video_id);
                info!(
                    id,
                    item, video_id, deleted, "presentation: the item's thumbnail forgotten"
                );
            }
            info!(id, item, "presentation: an item removed");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, "no such item").into_response(),
        Err(e) => store_error(e),
    }
}

/// Whether video row `video_id` still exists (an unreadable store reads as
/// "exists": a thumbnail is never deleted on a guess).
async fn video_row_exists(state: &AppState, video_id: i64) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT 1 FROM videos WHERE id = ?")
        .bind(video_id)
        .fetch_optional(&state.pool)
        .await
        .map_or(true, |row| row.is_some())
}

/// At the first thumbnail asked in this process (per thumbnail folder):
/// delete the thumbnails of videos that are gone ([`thumb::sweep`]). An
/// unreadable store sweeps nothing until the next start.
async fn sweep_thumbs_once(state: &AppState) {
    static SWEPT: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());
    let dir = thumbs_dir(state);
    // Claimed before the work, so two first asks never both sweep. A failed
    // read of the ids sweeps nothing until the next start (only a clean-up).
    {
        let mut swept = SWEPT.lock().unwrap_or_else(|p| p.into_inner());
        if swept.contains(&dir) {
            return;
        }
        swept.push(dir.clone());
    }
    let ids: Vec<i64> = match sqlx::query_scalar("SELECT id FROM videos")
        .fetch_all(&state.pool)
        .await
    {
        Ok(ids) => ids,
        Err(e) => {
            warn!(%e, "presentation: the thumbnail sweep could not read the videos - none this run");
            return;
        }
    };
    {
        // Its file listing and deletes are blocking I/O: off the runtime's
        // workers. A thumbnail made meanwhile for a video newer than `ids`
        // may go too; its next ask makes it again.
        let at = dir.clone();
        let gone =
            tokio::task::spawn_blocking(move || thumb::sweep(&at, &ids.into_iter().collect()))
                .await
                .unwrap_or(0);
        info!(gone, "presentation: thumbnails of deleted videos removed");
    }
}

/// `<data dir>/thumbs`, next to `uploads`.
fn thumbs_dir(state: &AppState) -> std::path::PathBuf {
    let data = state
        .cache_dir
        .parent()
        .unwrap_or(state.cache_dir.as_path());
    data.join("thumbs")
}

/// `GET /api/v1/presentations/{id}/items/{item}/thumb` (#362 page redesign):
/// the item's thumbnail JPEG, made at the first ask ([`thumb::ensure`]).
/// 404 for no such item, a sound (its picture is black) or an item not made
/// yet; 503 before the tools are ready; 500 when ffmpeg made none (the
/// page then shows the kind's sign).
pub async fn thumb(State(state): State<AppState>, Path((id, item)): Path<(i64, i64)>) -> Response {
    if let Err(r) = presentation(&state, id).await {
        return *r;
    }
    sweep_thumbs_once(&state).await;
    type Row = (i64, String, Option<String>, bool);
    let row: Result<Option<Row>, _> = sqlx::query_as(concat!(
        "SELECT i.video_id, ",
        store::item_kind!(),
        ", v.file_path, v.normalized = 1 \
         FROM presentation_items i JOIN videos v ON v.id = i.video_id \
         WHERE i.id = ? AND i.playlist_id = ?",
    ))
    .bind(item)
    .bind(id)
    .fetch_optional(&state.pool)
    .await;
    let (video_id, kind, file, ready) = match row {
        Ok(Some(r)) => r,
        Ok(None) => return (StatusCode::NOT_FOUND, "no such item").into_response(),
        Err(e) => return store_error(e),
    };
    if !has_thumb(&kind) {
        let why = match kind.as_str() {
            "audio" => "a sound has no picture",
            _ => "a web page has no thumbnail",
        };
        return (StatusCode::NOT_FOUND, why).into_response();
    }
    let Some(file) = file.filter(|_| ready) else {
        return (StatusCode::NOT_FOUND, "the item is not made yet").into_response();
    };
    let ffmpeg = match state.tool_paths.read().await.as_ref() {
        Some(t) => ContainedFfmpeg(t.ffmpeg.clone()),
        None => return (StatusCode::SERVICE_UNAVAILABLE, "ffmpeg not ready yet").into_response(),
    };
    let dir = thumbs_dir(&state);
    let made = match thumb::ensure(&dir, video_id, std::path::Path::new(&file), &ffmpeg).await {
        Ok(p) => Ok(tokio::fs::read(p).await),
        Err(e) => Err(e),
    };
    match made {
        Ok(Ok(bytes)) => (
            [
                (axum::http::header::CONTENT_TYPE, "image/jpeg"),
                (axum::http::header::CACHE_CONTROL, "private, max-age=86400"),
            ],
            bytes,
        )
            .into_response(),
        Ok(Err(e)) => {
            warn!(id, item, video_id, %e, "presentation: the thumbnail could not be read");
            (StatusCode::INTERNAL_SERVER_ERROR, "no thumbnail").into_response()
        }
        Err(e) => {
            warn!(id, item, video_id, %e, "presentation: no thumbnail made");
            (StatusCode::INTERNAL_SERVER_ERROR, "no thumbnail").into_response()
        }
    }
}

#[path = "presentations_slideshow.rs"]
mod slideshow;
pub use slideshow::set_slideshow;

#[path = "presentations_web.rs"]
mod web;
pub use web::{add_web_page, set_web_page};

#[path = "presentations_ndi.rs"]
mod ndi;
pub use ndi::{add_ndi_input, ndi_sources, set_ndi_input};

#[cfg(test)]
#[path = "presentations_tests.rs"]
mod tests;
