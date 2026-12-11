//! #378: `PUT /api/v1/presentations/{id}/slideshow {on, slide_ms, fade_ms,
//! loop}` — the whole settings replaced (`sp_core::presentation_slideshow`),
//! 400 with the refusal's text for a time out of range, 404 for no
//! presentation, 204 when stored. What already plays keeps its part: a new
//! time applies from the next item.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use sp_core::presentation_slideshow::Slideshow;
use tracing::info;

use super::{parse, presentation, store_error};
use crate::AppState;
use crate::presentation::slideshow;

pub async fn set_slideshow(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    body: Bytes,
) -> Response {
    if let Err(r) = presentation(&state, id).await {
        return *r;
    }
    let show: Slideshow = match parse(&body) {
        Ok(b) => b,
        Err(r) => return *r,
    };
    let show = match show.checked() {
        Ok(show) => show,
        Err(why) => return (StatusCode::BAD_REQUEST, why.text()).into_response(),
    };
    match slideshow::set(&state.pool, id, show).await {
        Ok(true) => {
            info!(
                id,
                on = show.on,
                slide_ms = show.slide_ms,
                fade_ms = show.fade_ms,
                looped = show.looped,
                "presentation: the slideshow set"
            );
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, "no such presentation").into_response(),
        Err(e) => store_error(e),
    }
}
