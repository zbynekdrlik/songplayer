//! #380: the seek bar's pictures (`presentation::scrub`).
//!
//! - `GET /api/v1/videos/{id}/scrub/{strip}` (0 to 9): ten small pictures side
//!   by side.
//! - `GET /api/v1/videos/{id}/scrub/at/{ms}`: the picture at that place.
//!
//! `x-scrub-made` says whether ffmpeg made the picture for this answer.
//! 204 = no picture there (the bar then shows the time alone), 503 before the
//! tools are ready, 500 when ffmpeg failed.

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use tracing::warn;

use crate::AppState;
use crate::lyrics::heavy_slot;
use crate::presentation::import::ContainedFfmpeg;
use crate::presentation::scrub::{self, Maker, Strip};

/// `true` = ffmpeg made this picture for this answer (the live gate reads it).
const MADE: &str = "x-scrub-made";

pub async fn strip(State(state): State<AppState>, Path((id, n)): Path<(i64, usize)>) -> Response {
    picture(&state, id, Ask::Strip(n)).await
}

pub async fn at(State(state): State<AppState>, Path((id, ms)): Path<(i64, u64)>) -> Response {
    picture(&state, id, Ask::At(ms)).await
}

#[derive(Debug)]
enum Ask {
    Strip(usize),
    At(u64),
}

async fn picture(state: &AppState, id: i64, ask: Ask) -> Response {
    let ffmpeg = match state.tool_paths.read().await.as_ref() {
        Some(t) => ContainedFfmpeg(t.ffmpeg.clone()),
        None => return (StatusCode::SERVICE_UNAVAILABLE, "ffmpeg not ready yet").into_response(),
    };
    heavy_slot::refresh_containment(&state.pool).await;
    let maker = Maker {
        pool: &state.pool,
        cache_dir: &state.cache_dir,
        transcoder: &ffmpeg,
        has_memory: &|| heavy_slot::has_memory(heavy_slot::IMPORT_MIN_FREE_BYTES),
    };
    let made = match ask {
        Ask::Strip(n) => scrub::strip(&maker, id, n).await,
        Ask::At(ms) => scrub::picture_at(&maker, id, ms)
            .await
            .map(|p| p.map(|jpeg| Strip { jpeg, made: true })),
    };
    match made {
        Ok(Some(Strip { jpeg, made })) => (
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "private, max-age=86400"),
            ],
            // Made by ffmpeg for this answer, not read from the cache.
            [(MADE, if made { "true" } else { "false" })],
            jpeg,
        )
            .into_response(),
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => {
            warn!(id, ?ask, %e, "scrub: no picture made");
            (StatusCode::INTERNAL_SERVER_ERROR, "no picture").into_response()
        }
    }
}

#[cfg(test)]
#[path = "scrub_tests.rs"]
mod tests;
