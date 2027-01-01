//! #415: a computer that sends NDI, as an item of a presentation.
//!
//! - `POST /api/v1/presentations/{id}/ndi-inputs` `{title?, input: {source,
//!   crop_left?, crop_top?, crop_right?, crop_bottom?, gain_db?,
//!   vban?: {stream, from?, port?}, dante?: bool}}` → 201
//!   `{item_id, video_id, title}`: the last item. Without a title it takes
//!   the source's name. With `vban` its sound comes from that stream, with
//!   `dante` from SongPlayer's Dante input (#449); then `source` may be
//!   empty (sound alone).
//! - `PUT /api/v1/presentations/{id}/items/{item}/ndi-input` the same `input`
//!   → 204: the whole settings replaced, on the program at once when it plays;
//!   404 when the item is no NDI input.
//! - `GET /api/v1/ndi/sources` → the names on the network now, without those on
//!   the Dante network: nothing is received from there.
//! - The limits: `sp_core::ndi_item`, and never this node's own `SP-program`; a refusal is a 400 with its Slovak text.
//! - `GET /api/v1/presentations/{id}`: the item's `kind` is `ndi` and its
//!   settings are `ndi_input`.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use sp_core::ndi_item::{NdiItem, NdiItemError};
use tracing::info;

use super::web::PageAdded;
use super::{BAD_TITLE, is_title, parse, presentation, store_error};
use crate::AppState;
use crate::presentation::ndi::{add_ndi, set_ndi};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewInputBody {
    #[serde(default)]
    pub title: Option<String>,
    pub input: NdiItem,
}

fn checked(state: &AppState, input: NdiItem) -> Result<NdiItem, Box<Response>> {
    let refused =
        |why: NdiItemError| Box::new((StatusCode::BAD_REQUEST, why.text()).into_response());
    let input = input.checked().map_err(refused)?;
    let discover = &state.program_bus.max().ndi.discover;
    match discover.is_own(&input.source) {
        true => Err(refused(NdiItemError::Own)),
        false => Ok(input),
    }
}

pub async fn add_ndi_input(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    body: Bytes,
) -> Response {
    add(&state, id, &body).await.unwrap_or_else(|r| *r)
}

async fn add(state: &AppState, id: i64, body: &Bytes) -> Result<Response, Box<Response>> {
    presentation(state, id).await?;
    let NewInputBody { title, input } = parse(body)?;
    let input = checked(state, input)?;
    let typed = title.unwrap_or_default().trim().to_string();
    let title = match typed.is_empty() {
        true => input.name().to_string(),
        false => typed,
    };
    if !is_title(&title) {
        return Err(Box::new(
            (StatusCode::BAD_REQUEST, BAD_TITLE).into_response(),
        ));
    }
    let now = chrono::Utc::now().timestamp_millis();
    match add_ndi(&state.pool, id, &title, &input, now).await {
        Ok((item_id, video_id)) => {
            info!(id, item_id, video_id, source = %input.source, "presentation: an NDI input");
            let added = PageAdded {
                item_id,
                video_id,
                title,
            };
            Ok((StatusCode::CREATED, Json(added)).into_response())
        }
        Err(e) => Err(Box::new(store_error(e))),
    }
}

pub async fn set_ndi_input(
    State(state): State<AppState>,
    Path((id, item)): Path<(i64, i64)>,
    body: Bytes,
) -> Response {
    set(&state, (id, item), &body).await.unwrap_or_else(|r| *r)
}

async fn set(
    state: &AppState,
    (id, item): (i64, i64),
    body: &Bytes,
) -> Result<Response, Box<Response>> {
    let input = checked(state, parse(body)?)?;
    match set_ndi(&state.pool, id, item, &input).await {
        Ok(true) => {
            info!(id, item, source = %input.source, "presentation: an NDI input's settings set");
            let live = state.ndi_health_registry.ndi_item(id);
            if let Some(live) = live.filter(|live| live.item_id == item) {
                live.set(input);
            }
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Ok(false) => Ok((StatusCode::NOT_FOUND, "no such NDI input").into_response()),
        Err(e) => Err(Box::new(store_error(e))),
    }
}

pub async fn ndi_sources(State(state): State<AppState>) -> Json<Vec<String>> {
    Json(state.program_bus.max().ndi.discover.sources())
}
