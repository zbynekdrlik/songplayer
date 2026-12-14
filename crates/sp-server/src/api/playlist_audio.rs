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
//!   (`active_profile`, the node setting; `source`, this playlist's) and
//!   PP's copy (`pp`, with when it came). Every accepted PUT asks the push
//!   to PP's peer to send again (`peer::playlist_fx_push::changed`; a node
//!   that pushes nowhere ignores it).
//! - #358: under `pp` the sound is EDITABLE. GET's `gain_db` / `eq` are the
//!   values that play (the edit made here under `pp`, else PP's copy, else
//!   the row; `edited` says an edit exists), and a PUT under `pp` writes the
//!   playlist's edit (profile `pp_edit`) and the register, never the row:
//!   SNV's own set stays for the switch back. A PUT may say the profile its
//!   values were loaded under (`?profile=snv|pp`, the panel always does): a
//!   profile switched since is 409 and nothing written, so a panel opened
//!   before a switch never writes its values into the other set.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sp_core::audio_fx::{EqBand, PlaylistFx, validate};
use sp_core::audio_fx_profile::FxProfile;
use tracing::{error, info};

use super::AppState;
use crate::db::models_playlist_fx::{get_playlist_fx, set_playlist_fx};
use crate::db::models_playlist_fx_profiles::{PROFILE_PP, PROFILE_PP_EDIT, copy_of, set_copy};
use crate::playback::playlist_fx_profile::{active_fx, read_profile};

/// #278: every PUT writes the row and the live register under this one
/// lock (#355: it lives with the register, `playback::playlist_fx::WRITES`,
/// shared with a push from PP and the active-set pass).
pub(crate) use crate::playback::playlist_fx::WRITES;

/// The answer of `GET …/audio`.
#[derive(Debug, Serialize)]
pub struct PlaylistAudioView {
    pub gain_db: f64,
    pub eq: Vec<EqBand>,
    pub generation: u64,
    /// #355: the node's `audio_fx_profile`.
    pub active_profile: FxProfile,
    /// #355: the set this playlist plays (`pp` under the PP profile with an
    /// edit or PP's copy).
    pub source: FxProfile,
    /// #358: an edit made here under `pp` plays (not PP's copy as sent).
    pub edited: bool,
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
    let edit = match copy_of(&state.pool, id, PROFILE_PP_EDIT).await {
        Ok(edit) => edit.map(|e| e.fx),
        Err(e) => {
            error!(id, %e, "playlist audio: reading the edit under PP failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let active_profile = read_profile(&state.pool).await;
    let edited = active_profile == FxProfile::Pp && edit.is_some();
    let working = edit.or_else(|| copy.as_ref().map(|c| c.fx.clone()));
    let (source, plays) = active_fx(active_profile, fx, working);
    Json(PlaylistAudioView {
        gain_db: plays.gain_db,
        eq: plays.eq,
        generation: crate::playback::playlist_fx::global().slot(id).generation(),
        active_profile,
        source,
        edited,
        pp: copy.map(|c| PpCopyView {
            gain_db: c.fx.gain_db,
            eq: c.fx.eq,
            received_at_ms: c.received_at_ms,
            from_node: c.from_node,
        }),
    })
    .into_response()
}

/// #358: `PUT …/audio?profile=snv|pp` — the profile the values were
/// loaded under (optional: a script without it writes the active set).
#[derive(Debug, serde::Deserialize)]
pub struct PutQuery {
    pub profile: Option<String>,
}

pub async fn put_playlist_audio(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    axum::extract::Query(query): axum::extract::Query<PutQuery>,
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
    let profile = read_profile(&state.pool).await;
    if let Some(loaded) = query.profile.as_deref()
        && sp_core::audio_fx_profile::profile(Some(loaded)) != profile
    {
        info!(
            id,
            loaded,
            now = profile.as_str(),
            "playlist audio: refused, the profile switched since the load"
        );
        return (StatusCode::CONFLICT, PROFILE_SWITCHED).into_response();
    }
    match write_set(&state.pool, id, profile, &fx).await {
        Ok(true) => {
            info!(
                id,
                gain_db = fx.gain_db,
                bands = fx.eq.len(),
                enabled = fx.eq.iter().filter(|b| b.enabled).count(),
                set = profile.as_str(),
                "playlist audio set"
            );
            // #389: a presentation plays its own sound + the global gain
            // (never on an edit of PP's copy: it carries PP's).
            let plays =
                crate::playback::playlist_fx_profile::plays_now(&state.pool, id, profile, fx).await;
            crate::playback::playlist_fx::global().set(id, plays);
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

/// The 409's text (the panel names it in Slovak, `audio_fx_send::answer_sk`).
pub const PROFILE_SWITCHED: &str = "the playlist sound profile switched since the load";

/// Write `fx` into the set `profile` edits: the row under `snv`, the
/// playlist's edit under `pp` (#358). `false` = no such playlist.
async fn write_set(
    pool: &sqlx::SqlitePool,
    id: i64,
    profile: FxProfile,
    fx: &PlaylistFx,
) -> Result<bool, sqlx::Error> {
    match profile {
        FxProfile::Snv => set_playlist_fx(pool, id, fx).await,
        FxProfile::Pp => {
            if get_playlist_fx(pool, id).await?.is_none() {
                return Ok(false);
            }
            let now = chrono::Utc::now().timestamp_millis();
            set_copy(pool, id, PROFILE_PP_EDIT, fx, now, "local").await?;
            Ok(true)
        }
    }
}

#[cfg(test)]
#[path = "playlist_audio_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "playlist_audio_tests_pp_edit.rs"]
mod tests_pp_edit;
