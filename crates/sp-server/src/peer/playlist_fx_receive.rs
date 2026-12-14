//! #355: `PUT /api/v1/peer/playlist-fx` — a peer (PP) pushes its playlists'
//! sound; this node (SNV) keeps it as profile `pp`.
//!
//! Behind the peer API's guard (`peer::api::guard`: 404 not serving, 401
//! without this node's key, 503 while paused — the same contract as every
//! peer route). The body is parsed strictly (`playlist_fx_wire::parse`,
//! 400 with the reason, nothing written). Each pushed playlist is matched
//! to ONE of this node's (`sp_core::audio_fx_profile::match_playlist`: the
//! YouTube playlist id, else the exact name; a local playlist taken once,
//! a later entry for it is unmatched); the profile is replaced whole with
//! its receipt (`models_playlist_fx_profiles::replace_profile`), then the
//! live register takes the active set (`playlist_fx_profile::sync`: under
//! `pp` the matched playlists crossfade to PP's sound at once). All of it
//! under the playlist sounds' one write lock (`playback::playlist_fx::WRITES`).
//! The answer names what matched: `{matched, unmatched}`.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use sp_core::audio_fx::PlaylistFx;
use sp_core::audio_fx_profile::{LocalPlaylist, match_playlist};
use tracing::{info, warn};

use super::Exchange;
use super::playlist_fx_wire::{Push, PushAnswer, PushedPlaylist, parse};
use crate::db::models_playlist_fx_profiles::{PROFILE_PP, local_playlists, replace_profile};

/// Which local playlist each pushed one is: (matched (id, sound), the names
/// of the unmatched ones, in the push's order). Two passes: first every
/// entry whose YouTube playlist id names a local playlist, then the rest by
/// name, so an entry matched by its id is never beaten by an earlier one
/// matched by name. A local playlist is taken once (a later entry for it
/// is unmatched).
pub fn matched(push: &Push, local: &[LocalPlaylist]) -> (Vec<(i64, PlaylistFx)>, Vec<String>) {
    let by_id = |p: &PushedPlaylist| {
        p.youtube_playlist_id.as_deref().is_some_and(|id| {
            local
                .iter()
                .any(|l| l.youtube_playlist_id.as_deref() == Some(id))
        })
    };
    let mut ids: Vec<Option<i64>> = vec![None; push.playlists.len()];
    let mut taken: Vec<(i64, PlaylistFx)> = Vec::new();
    for pass_by_id in [true, false] {
        for (i, p) in push.playlists.iter().enumerate() {
            if by_id(p) != pass_by_id {
                continue;
            }
            let found = match_playlist(p.youtube_playlist_id.as_deref(), &p.name, local);
            if let Some(id) = found.filter(|id| !taken.iter().any(|(t, _)| t == id)) {
                taken.push((id, p.fx()));
                ids[i] = Some(id);
            }
        }
    }
    let unmatched = push
        .playlists
        .iter()
        .zip(&ids)
        .filter(|(_, id)| id.is_none())
        .map(|(p, _)| p.name.clone())
        .collect();
    (taken, unmatched)
}

pub(super) async fn route(State(ex): State<Arc<Exchange>>, body: Bytes) -> Response {
    let push = match parse(&body) {
        Ok(push) => push,
        Err(why) => {
            warn!(why, "peer API: a playlist sound push was refused");
            return (StatusCode::BAD_REQUEST, why).into_response();
        }
    };
    let _held = crate::playback::playlist_fx::WRITES.lock().await;
    let local = match local_playlists(&ex.pool).await {
        Ok(local) => local,
        Err(e) => {
            warn!(%e, "peer API: reading the playlists for a sound push failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let (taken, unmatched) = matched(&push, &local);
    let now = super::wire::now_ms();
    let gain = push.presentation_gain_db;
    if let Err(e) = replace_profile(
        &ex.pool, PROFILE_PP, &push.node, now, gain, &taken, &unmatched,
    )
    .await
    {
        warn!(%e, "peer API: storing a playlist sound push failed");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let applied = crate::playback::playlist_fx_profile::sync(&ex.pool, ex.fx).await;
    info!(
        node = %push.node,
        pushed = push.playlists.len(),
        matched = taken.len(),
        unmatched = ?unmatched,
        presentation_gain_db = gain,
        playing_now = applied.map(|(_, changed)| changed).unwrap_or(0),
        "peer API: a peer's playlist sound was stored"
    );
    Json(PushAnswer {
        matched: taken.len(),
        unmatched,
    })
    .into_response()
}

#[cfg(test)]
#[path = "playlist_fx_receive_tests.rs"]
mod tests;
