//! #415: a file for a web page that asks for one.
//!
//! `POST /api/v1/presentations/{id}/items/{item}/web-page/files?ask=N&name=…`,
//! the file as the body → `{"file": <number>}`; the view's answer to question N
//! then names the numbers (`web_page_view`). 409 when the page does not ask
//! for a file (any more), 413 over [`MAX_BYTES`], 507 on a full disk; all with a
//! Slovak text. The name gives only its extension and is never logged.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State as Extract};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tracing::{info, warn};

use super::web_page_view::own_page;
use super::web_pages::{conflict, found};
use crate::AppState;
use crate::web_host::available;
use crate::web_host::files::{MAX_BYTES, Slot};
use crate::web_host::pages::NoSlot;

const OVER_SK: &str = "Stránka už na súbor nečaká.";

#[derive(Deserialize)]
pub struct For {
    ask: u64,
    #[serde(default)]
    name: String,
}

/// Why a file did not come.
#[derive(Debug, thiserror::Error)]
enum NoFile {
    #[error("it is too big")]
    TooBig,
    #[error("the line of who sends it broke")]
    Broken,
    #[error("the disk: {0}")]
    Disk(#[from] std::io::Error),
}

/// Write the body, at most `most` bytes; how many came.
async fn write(body: Body, slot: &Slot, most: u64) -> Result<u64, NoFile> {
    let mut file = slot.create().await?;
    let mut body = body.into_data_stream();
    let mut came = 0;
    while let Some(part) = body.next().await {
        let part = part.map_err(|_| NoFile::Broken)?;
        came += part.len() as u64;
        if came > most {
            return Err(NoFile::TooBig);
        }
        file.write_all(&part).await?;
    }
    file.flush().await?;
    Ok(came)
}

pub async fn upload(
    Extract(state): Extract<AppState>,
    Path(at): Path<(i64, i64)>,
    Query(asked): Query<For>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    take(&state, at, &asked, &headers, body, MAX_BYTES).await
}

async fn take(
    state: &AppState,
    at: (i64, i64),
    asked: &For,
    headers: &HeaderMap,
    body: Body,
    most: u64,
) -> Response {
    if let Err(r) = own_page(headers) {
        return *r;
    }
    let page = match found(state, at, available()).await {
        Ok((page, _)) => page,
        Err(r) => return *r,
    };
    let too_big = || (StatusCode::PAYLOAD_TOO_LARGE, "Súbor je väčší ako 90 MB.").into_response();
    let said = headers.get(header::CONTENT_LENGTH);
    let said = said.and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    if said.is_some_and(|bytes| bytes > most) {
        return too_big();
    }
    let slot = match state.web_host.file_slot(page, asked.ask, &asked.name) {
        Ok(slot) => slot,
        Err(NoSlot::NotAsked) => return conflict(OVER_SK),
        Err(NoSlot::NoRoom) => {
            warn!(page, "web page: no file is taken, the disk is nearly full");
            let why = "Na disku počítača so SongPlayerom je málo miesta.";
            return (StatusCode::INSUFFICIENT_STORAGE, why).into_response();
        }
    };
    let written = write(body, &slot, most).await;
    match written {
        Ok(bytes) if state.web_host.file_came(page, asked.ask, &slot) => {
            info!(page, bytes, "web page: a file came for it");
            Json(json!({ "file": slot.number })).into_response()
        }
        Ok(_) => conflict(OVER_SK),
        Err(why) => {
            warn!(page, %why, "web page: a file for it did not come");
            if let Err(e) = tokio::fs::remove_file(&slot.path).await {
                warn!(page, %e, "web page: its part stays until the page is closed");
            }
            match why {
                NoFile::TooBig => too_big(),
                NoFile::Broken => (StatusCode::BAD_REQUEST, "the body broke off").into_response(),
                NoFile::Disk(_) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Súbor sa nepodarilo uložiť.",
                )
                    .into_response(),
            }
        }
    }
}

#[cfg(test)]
#[path = "web_page_files_tests.rs"]
mod tests;
