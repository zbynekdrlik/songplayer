//! #415: a web page as an item of a presentation.
//!
//! - `POST /api/v1/presentations/{id}/web-pages` `{title?, page:
//!   {url, width?, height?, zoom_percent?, gain_db?, keep_loaded?,
//!   css?}}` → 201
//!   `{item_id, video_id, title}`: the page is the last item. Without a
//!   title it takes the address's host name.
//! - `PUT /api/v1/presentations/{id}/items/{item}/web-page` the same `page`
//!   → 204: the whole settings replaced (what is left out gets its default); 404
//!   when the item is no page. The title is renamed like any item's.
//! - The limits and the defaults: `sp_core::web_page`. A refusal is a 400
//!   with its Slovak text, shown as it is in the dashboard. An address that
//!   leads to this PC is refused (`presentation::web_address`).
//! - `GET /api/v1/presentations/{id}`: the item's `kind` is `web` and its
//!   settings are `web_page`; `web_host` says whether this server can show
//!   pages. While it cannot, a page is not `ready` and play-video answers
//!   409: nothing changes on the program.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sp_core::web_page::{WebPage, WebPageError};
use tracing::{error, info};

use super::{BAD_TITLE, is_title, parse, presentation, store_error};
use crate::AppState;
use crate::presentation::store;
use crate::presentation::web_address::{AddressError, Network, System, check};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPageBody {
    #[serde(default)]
    pub title: Option<String>,
    pub page: WebPage,
}

#[derive(Serialize)]
pub struct PageAdded {
    pub item_id: i64,
    pub video_id: i64,
    pub title: String,
}

/// `page` as it is stored, its address checked against `network`, and the
/// address's host; else the refusal.
async fn checked(page: WebPage, network: &dyn Network) -> Result<(WebPage, String), Box<Response>> {
    let refuse =
        |why: WebPageError| Box::new((StatusCode::BAD_REQUEST, why.text()).into_response());
    let page = page.checked().map_err(refuse)?;
    match check(&page.url, network).await {
        Ok(url) => {
            let host = url.host_str().unwrap_or_default().to_string();
            let url = url.to_string();
            Ok((WebPage { url, ..page }, host))
        }
        Err(AddressError::Refused(why)) => Err(refuse(why)),
        Err(e @ AddressError::Own(_)) => {
            error!(%e, "web page: the address could not be checked - not saved");
            Err(Box::new(StatusCode::INTERNAL_SERVER_ERROR.into_response()))
        }
    }
}

pub async fn add_web_page(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    body: Bytes,
) -> Response {
    add(&state, id, &body, &System).await
}

async fn add(state: &AppState, id: i64, body: &Bytes, network: &dyn Network) -> Response {
    if let Err(r) = presentation(state, id).await {
        return *r;
    }
    let NewPageBody { title, page } = match parse(body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    let title = title.unwrap_or_default().trim().to_string();
    if !title.is_empty() && !is_title(&title) {
        return (StatusCode::BAD_REQUEST, BAD_TITLE).into_response();
    }
    let (page, host) = match checked(page, network).await {
        Ok(checked) => checked,
        Err(r) => return *r,
    };
    // A host name can be longer than a title.
    let title = match title.is_empty() {
        true => host.chars().take(200).collect(),
        false => title,
    };
    let now = chrono::Utc::now().timestamp_millis();
    match store::add_web_page(&state.pool, id, &title, &page, now).await {
        Ok((item_id, video_id)) => {
            // The host alone: an address can carry a room's password.
            info!(id, item_id, video_id, %host, "presentation: a web page");
            let added = PageAdded {
                item_id,
                video_id,
                title,
            };
            (StatusCode::CREATED, Json(added)).into_response()
        }
        Err(e) => store_error(e),
    }
}

pub async fn set_web_page(
    State(state): State<AppState>,
    Path((id, item)): Path<(i64, i64)>,
    body: Bytes,
) -> Response {
    set(&state, (id, item), &body, &System).await
}

async fn set(
    state: &AppState,
    (id, item): (i64, i64),
    body: &Bytes,
    network: &dyn Network,
) -> Response {
    let page: WebPage = match parse(body) {
        Ok(p) => p,
        Err(r) => return *r,
    };
    let (page, host) = match checked(page, network).await {
        Ok(checked) => checked,
        Err(r) => return *r,
    };
    match store::set_web_page(&state.pool, id, item, &page).await {
        Ok(true) => {
            info!(id, item, %host, "presentation: a web page's settings set");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, "no such web page").into_response(),
        Err(e) => store_error(e),
    }
}
