//! #242: a playlist's own sound over HTTP.
//!
//! - `GET /api/v1/playlists/{id}/audio` → `{gain_db, eq, generation}`: the
//!   row's settings and the live register's generation (it moves on every
//!   set, so a client sees the change applied).
//! - `PUT /api/v1/playlists/{id}/audio` with `{gain_db, eq}`
//!   (`sp_core::audio_fx::PlaylistFx`, unknown fields refused) → 204. A body
//!   that does not read, or a value past a limit, is 400 with the reason and
//!   nothing written; an unknown playlist is 404. The row is written FIRST,
//!   then the live register, so a restart never loses a change the stream
//!   already played. #278: both under ONE lock ([`WRITES`]).
//! - #355: the row is the node's OWN set. GET also says which set plays
//!   (`active_profile`, the node setting; `source`, this playlist's: `pp`
//!   only while it has PP's copy) and PP's copy (`pp`, with when it came).
//!   A PUT writes the row always, but the live register only while the
//!   playlist plays its own set (`source` `snv`): under `pp` with a copy,
//!   the copy keeps playing. Every accepted PUT asks the push to PP's peer
//!   to send again (`peer::playlist_fx_push::changed`; a node that pushes
//!   nowhere ignores it).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sp_core::audio_fx::{EqBand, PlaylistFx, validate};
use sp_core::audio_fx_profile::FxProfile;
use tracing::{error, info, warn};

use super::AppState;
use crate::db::models_playlist_fx::{get_playlist_fx, set_playlist_fx};
use crate::db::models_playlist_fx_profiles::{PROFILE_PP, copy_of};
use crate::playback::playlist_fx_profile::{read_profile, source_of};

/// #278: every PUT writes the row and the live register under this one
/// lock, so the register always holds what the row was last written with.
/// The live panel gives a send up after 10 s and its successor may overlap
/// it; unlocked, the earlier PUT could set the register after the later one
/// wrote the row, a step behind until the panel sent again.
pub(crate) static WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The answer of `GET …/audio`.
#[derive(Debug, Serialize)]
pub struct PlaylistAudioView {
    pub gain_db: f64,
    pub eq: Vec<EqBand>,
    pub generation: u64,
    /// #355: the node's `audio_fx_profile`.
    pub active_profile: FxProfile,
    /// #355: the set this playlist plays (`pp` only with PP's copy).
    pub source: FxProfile,
    /// #355: PP's copy, if one came.
    pub pp: Option<PpCopyView>,
}

/// #355: PP's copy of a playlist's sound.
#[derive(Debug, Serialize)]
pub struct PpCopyView {
    pub gain_db: f64,
    pub eq: Vec<EqBand>,
    pub received_at_ms: i64,
    pub from_node: String,
}

pub async fn get_playlist_audio(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let fx = match get_playlist_fx(&state.pool, id).await {
        Ok(Some(fx)) => fx,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => {
            error!(id, %e, "playlist audio: reading the row failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let copy = match copy_of(&state.pool, id, PROFILE_PP).await {
        Ok(copy) => copy,
        Err(e) => {
            error!(id, %e, "playlist audio: reading PP's copy failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let active_profile = read_profile(&state.pool).await;
    let source = crate::playback::playlist_fx_profile::active_fx(
        active_profile,
        PlaylistFx::default(),
        copy.as_ref().map(|c| c.fx.clone()),
    )
    .0;
    Json(PlaylistAudioView {
        gain_db: fx.gain_db,
        eq: fx.eq,
        generation: crate::playback::playlist_fx::global().slot(id).generation(),
        active_profile,
        source,
        pp: copy.map(|c| PpCopyView {
            gain_db: c.fx.gain_db,
            eq: c.fx.eq,
            received_at_ms: c.received_at_ms,
            from_node: c.from_node,
        }),
    })
    .into_response()
}

pub async fn put_playlist_audio(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    body: Bytes,
) -> Response {
    let fx: PlaylistFx = match serde_json::from_slice(&body) {
        Ok(fx) => fx,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("audio body: {e}")).into_response(),
    };
    if let Err(e) = validate(&fx) {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    let _held = WRITES.lock().await;
    match set_playlist_fx(&state.pool, id, &fx).await {
        Ok(true) => {
            // #355: under `pp` with PP's copy, the copy keeps playing.
            let source = source_of(&state.pool, id).await.unwrap_or_else(|e| {
                warn!(id, %e, "playlist audio: reading the active set failed - the row plays");
                FxProfile::Snv
            });
            info!(
                id,
                gain_db = fx.gain_db,
                bands = fx.eq.len(),
                enabled = fx.eq.iter().filter(|b| b.enabled).count(),
                plays = source.as_str(),
                "playlist audio set"
            );
            if source == FxProfile::Snv {
                crate::playback::playlist_fx::global().set(id, fx);
            }
            crate::peer::playlist_fx_push::changed();
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => {
            error!(id, %e, "playlist audio: the row was not written");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[cfg(test)]
#[path = "playlist_audio_tests.rs"]
mod tests;
