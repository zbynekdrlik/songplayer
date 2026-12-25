//! #415: the web pages that are loaded, and the hand on them.
//!
//! - `GET /api/v1/web-pages`: `{available, limit, host: {state, cef?,
//!   reason?, starts}, pages: [{page_id, presentation_id, item_id, state,
//!   reason?, http_status?, live, clicked, keep_loaded, crashes, pictures,
//!   sound_blocks}]}`. A page that is not listed is not loaded. `state`:
//!   `loading`, `ready`, `failed` (its Slovak `reason`), `crashed` (it is
//!   loaded again by itself). `host.state`: `off`, `starting`, `running`,
//!   `waiting`.
//! - `POST /api/v1/presentations/{id}/items/{item}/web-page/open` → 204: load
//!   the page for the operator's hand. The program does not change. 409 with
//!   a Slovak text when three pages are loaded and none may be closed.
//! - `POST …/web-page/input` `{type, …}` → 204 (`sp_web::protocol::Input`):
//!   `move {x, y}`, `click {x, y, count?}`, `press {x, y, count?}` (the button
//!   stays down over the moves until `release {x, y}`), `scroll {x, y, dx?,
//!   dy?}`, `key {key}`, `text {text}`, `back`, `reload`; the points are page
//!   pixels. 409 while the page is not loaded or not ready, 400 for a point
//!   outside it.
//! - `POST …/web-page/files`: a file for a page that asks for one
//!   (`web_page_files`).
//! - `GET …/web-page/view.ws`: the page's pictures and the hand on it, live
//!   (`web_page_view`).
//! - `POST /api/v1/web-pages/logout` → 204: every page is signed out, its
//!   logins are deleted (`web_host::sign_out`); loaded pages load again. 500
//!   when they could not be, 503 while it takes longer; both with a Slovak
//!   text. 403 for a page of another host.
//! - 404 when the item is no web page. While this server cannot show pages
//!   (`web_host::available`), `open` and `input` answer 409.

use std::time::Instant;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State as Extract};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sp_core::ndi_item::PlayingNdi;
use sp_core::web_page::{NO_HOST_SK, PlayingPage};
use sp_web::protocol::{Input, InputError};
use tracing::{info, warn};

use super::presentations::{parse, store_error};
use super::web_page_view::own_page;
use crate::AppState;
use crate::playback::ndi_health::PipelineHealthSnapshot;
use crate::web_host::client::HostState;
use crate::web_host::pages::{MAX_LOADED, NoHand, PageStatus, Refused, State, Why};
use crate::web_host::sign_out::NotOut;
use crate::web_host::{available, stored};

#[derive(Serialize)]
struct Host {
    state: &'static str,
    cef: Option<String>,
    reason: Option<String>,
    /// Hosts that ran since SongPlayer started.
    starts: u64,
}

#[derive(Serialize)]
struct Page {
    page_id: i64,
    presentation_id: Option<i64>,
    item_id: Option<i64>,
    state: &'static str,
    reason: Option<String>,
    http_status: Option<i32>,
    live: bool,
    clicked: bool,
    keep_loaded: bool,
    crashes: u32,
    pictures: u64,
    sound_blocks: u64,
}

#[derive(Serialize)]
struct Answer {
    available: bool,
    limit: usize,
    host: Host,
    pages: Vec<Page>,
}

fn page(p: &PageStatus, items: &[stored::Of]) -> Page {
    let item = items.iter().find(|of| of.page == p.id);
    let counts = p.feed.counts();
    Page {
        page_id: p.id,
        presentation_id: item.map(|of| of.presentation),
        item_id: item.map(|of| of.item),
        state: p.state.name(),
        reason: p.reason.clone(),
        http_status: match p.state {
            State::Ready { http_status } => Some(http_status),
            _ => None,
        },
        live: p.live,
        clicked: p.clicked,
        keep_loaded: p.keep_loaded,
        crashes: p.crashes,
        pictures: counts.pictures,
        sound_blocks: counts.sound_blocks,
    }
}

pub async fn status(Extract(state): Extract<AppState>) -> Response {
    let items = match stored::items(&state.pool).await {
        Ok(items) => items,
        Err(e) => return store_error(e),
    };
    let now = state.web_host.status();
    let (name, cef, reason) = match now.host {
        HostState::Off => ("off", None, None),
        HostState::Starting => ("starting", None, None),
        HostState::Running { cef } => ("running", Some(cef), None),
        HostState::Waiting { reason } => ("waiting", None, Some(reason)),
    };
    Json(Answer {
        available: available(),
        limit: MAX_LOADED,
        host: Host {
            state: name,
            cef,
            reason,
            starts: now.starts,
        },
        pages: now.pages.iter().map(|p| page(p, &items)).collect(),
    })
    .into_response()
}

/// A row of `GET /api/v1/ndi/health` and the page or the NDI input its
/// presentation plays.
#[derive(Serialize)]
pub struct HealthRow {
    #[serde(flatten)]
    row: PipelineHealthSnapshot,
    web_page: Option<PlayingPage>,
    ndi_input: Option<PlayingNdi>,
}

/// The playlists' health with the pages they play.
pub async fn with_pages(state: &AppState) -> Vec<HealthRow> {
    let mut live = state.web_host.status().pages;
    live.retain(|p| p.live);
    // Read each second by every dashboard: the store only while one plays.
    let items = if live.is_empty() {
        Vec::new()
    } else {
        stored::items(&state.pool).await.unwrap_or_else(|e| {
            warn!(%e, "web page: the playing pages' items could not be read");
            Vec::new()
        })
    };
    let rows = state.ndi_health_registry.snapshots().into_iter();
    rows.map(|row| HealthRow {
        web_page: live.iter().map(|p| page(p, &items)).find_map(|p| {
            (p.presentation_id == Some(row.playlist_id)).then_some(PlayingPage {
                item_id: p.item_id?,
                state: p.state.to_string(),
                reason: p.reason,
            })
        }),
        ndi_input: state
            .ndi_health_registry
            .ndi_item(row.playlist_id)
            .map(|live| PlayingNdi {
                item_id: live.item_id,
                source: live.settings().name().to_string(),
                shows: live.shows(),
                quiet: live.is_quiet(Instant::now()),
            }),
        row,
    })
    .collect()
}

pub(super) fn conflict(text: &str) -> Response {
    (StatusCode::CONFLICT, text.to_string()).into_response()
}

/// The page of an item, once this server can show one (`can`).
pub(super) async fn found(
    state: &AppState,
    (id, item): (i64, i64),
    can: bool,
) -> Result<stored::Stored, Box<Response>> {
    match stored::of_item(&state.pool, id, item).await {
        Ok(Some(_)) if !can => Err(Box::new(conflict(NO_HOST_SK))),
        Ok(Some(found)) => Ok(found),
        Ok(None) => Err(Box::new(
            (StatusCode::NOT_FOUND, "no such web page").into_response(),
        )),
        Err(e) => Err(Box::new(store_error(e))),
    }
}

pub async fn open(Extract(state): Extract<AppState>, Path(at): Path<(i64, i64)>) -> Response {
    opened(&state, at, available()).await
}

async fn opened(state: &AppState, at: (i64, i64), can: bool) -> Response {
    let (page, settings) = match found(state, at, can).await {
        Ok(found) => found,
        Err(r) => return *r,
    };
    match state.web_host.load(page, &settings, Why::Clicked) {
        Ok(_) => {
            info!(id = at.0, item = at.1, page, "web page: opened by hand");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(full) => conflict(full.text()),
    }
}

pub async fn input(
    Extract(state): Extract<AppState>,
    Path(at): Path<(i64, i64)>,
    body: Bytes,
) -> Response {
    given(&state, at, &body, available()).await
}

async fn given(state: &AppState, at: (i64, i64), body: &Bytes, can: bool) -> Response {
    let input: Input = match parse(body) {
        Ok(input) => input,
        Err(r) => return *r,
    };
    let page = match found(state, at, can).await {
        Ok((page, _)) => page,
        Err(r) => return *r,
    };
    match state.web_host.input(page, input) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(Refused::NotLoaded) => conflict("Stránka nie je načítaná."),
        Err(Refused::NotOpen) => conflict(NoHand::Taken.text()),
        Err(Refused::NotReady) => conflict("Stránka ešte nie je pripravená."),
        Err(Refused::Input(InputError::Outside)) => {
            (StatusCode::BAD_REQUEST, "the point is not on the page").into_response()
        }
        Err(Refused::Input(InputError::Clicks)) => {
            (StatusCode::BAD_REQUEST, "count: 1 to 3").into_response()
        }
        Err(Refused::Input(InputError::Text)) => {
            (StatusCode::BAD_REQUEST, "the text is empty or too long").into_response()
        }
    }
}

pub async fn logout(Extract(state): Extract<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = own_page(&headers) {
        return *r;
    }
    if !available() {
        return conflict(NO_HOST_SK);
    }
    info!("web page: signing out of every page");
    match signed_out(state.web_host.sign_out().await) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => why.into_response(),
    }
}

fn signed_out(done: Result<(), NotOut>) -> Result<(), (StatusCode, &'static str)> {
    done.map_err(|why| match why {
        NotOut::Disk => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Prihlásenia sa nepodarilo zmazať.",
        ),
        NotOut::Later => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Prehliadač ešte neskončil, prihlásenia možno zostali. Skús to o chvíľu znova.",
        ),
    })
}

#[cfg(test)]
#[path = "web_pages_tests.rs"]
mod tests;
