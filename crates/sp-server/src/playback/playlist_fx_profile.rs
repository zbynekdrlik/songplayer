//! #355: the live register plays the ACTIVE set of playlist sounds.
//!
//! The node setting `audio_fx_profile` (`sp_core::audio_fx_profile`) names
//! the set: `snv` = every playlist's own row (#242), `pp` = the copy PP's
//! SongPlayer pushed (V46, `db::models_playlist_fx_profiles`), and a
//! playlist with no copy keeps its own ([`active_fx`]). It reaches every
//! output, because the register is what the decode thread applies.
//!
//! - [`active_set`] reads the setting and both sets; [`apply`] gives every
//!   slot whose value differs its active sound (`FxRegister::set_if_changed`),
//!   so a switch crossfades each changed playlist through the DSP's
//!   2400-frame ramp and moves nothing else.
//! - [`run`] re-reads it every [`SYNC_EVERY`] (the setting is read live),
//!   under the one write lock of the playlist sounds
//!   (`playlist_fx::WRITES`): the PUT of a row, a push from PP and
//!   this pass never interleave.
//! - [`status`]: the `/api/v1/status` block.

use std::time::Duration;

use sp_core::audio_fx::PlaylistFx;
use sp_core::audio_fx_profile::{FxProfile, FxProfileStatus, SETTING_AUDIO_FX_PROFILE, profile};
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use tracing::{info, warn};

use crate::db::models_playlist_fx::all_playlist_fx;
use crate::db::models_playlist_fx_profiles::{PROFILE_PP, copies, local_playlists, receipt};
use crate::playback::playlist_fx::FxRegister;

/// How often the setting and the sets are read again.
pub const SYNC_EVERY: Duration = Duration::from_secs(2);

/// The sound a playlist plays, and which set it comes from: PP's copy while
/// the profile is `pp` and the playlist has one, else its own.
pub fn active_fx(
    profile: FxProfile,
    own: PlaylistFx,
    copy: Option<PlaylistFx>,
) -> (FxProfile, PlaylistFx) {
    match (profile, copy) {
        (FxProfile::Pp, Some(copy)) => (FxProfile::Pp, copy),
        _ => (FxProfile::Snv, own),
    }
}

/// The stored profile; a failed read is the node's own set, with a WARN.
pub async fn read_profile(pool: &SqlitePool) -> FxProfile {
    match crate::db::models::get_setting(pool, SETTING_AUDIO_FX_PROFILE).await {
        Ok(raw) => profile(raw.as_deref()),
        Err(e) => {
            warn!(%e, "playlist sound: reading {SETTING_AUDIO_FX_PROFILE} failed - SNV's own set plays");
            FxProfile::Snv
        }
    }
}

/// Every playlist's active sound under the profile read now.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveSet {
    pub profile: FxProfile,
    /// (playlist id, the set its sound comes from, the sound), by id.
    pub playlists: Vec<(i64, FxProfile, PlaylistFx)>,
}

/// Read the profile and the sets it needs (PP's copies only under `pp`).
pub async fn active_set(pool: &SqlitePool) -> Result<ActiveSet, sqlx::Error> {
    let profile = read_profile(pool).await;
    let own = all_playlist_fx(pool).await?;
    let mut copies = match profile {
        FxProfile::Pp => copies(pool, PROFILE_PP).await?,
        FxProfile::Snv => Vec::new(),
    };
    let playlists = own
        .into_iter()
        .map(|(id, fx)| {
            let copy = copies
                .iter()
                .position(|c| c.playlist_id == id)
                .map(|i| copies.swap_remove(i).fx);
            let (from, fx) = active_fx(profile, fx, copy);
            (id, from, fx)
        })
        .collect();
    Ok(ActiveSet { profile, playlists })
}

/// Give every slot of `register` its active sound; how many changed.
pub fn apply(register: &FxRegister, set: &ActiveSet) -> usize {
    set.playlists
        .iter()
        .filter(|(id, _, fx)| register.set_if_changed(*id, fx.clone()))
        .count()
}

/// The set the playlist `playlist_id` plays now (its own when nothing else
/// says so).
pub async fn source_of(pool: &SqlitePool, playlist_id: i64) -> Result<FxProfile, sqlx::Error> {
    if read_profile(pool).await == FxProfile::Snv {
        return Ok(FxProfile::Snv);
    }
    let copy = crate::db::models_playlist_fx_profiles::copy_of(pool, playlist_id, PROFILE_PP);
    Ok(match copy.await? {
        Some(_) => FxProfile::Pp,
        None => FxProfile::Snv,
    })
}

/// Read the active set and apply it; `None` (with a WARN) when it could not
/// be read, so the register keeps what it plays.
pub async fn sync(pool: &SqlitePool, register: &FxRegister) -> Option<(ActiveSet, usize)> {
    match active_set(pool).await {
        Ok(set) => {
            let changed = apply(register, &set);
            Some((set, changed))
        }
        Err(e) => {
            warn!(%e, "playlist sound: reading the sets failed - the playlists keep their sound");
            None
        }
    }
}

/// How many playlists play PP's copy.
pub fn pp_count(set: &ActiveSet) -> usize {
    set.playlists
        .iter()
        .filter(|(_, from, _)| *from == FxProfile::Pp)
        .count()
}

/// Whether a pass that read `now` is announced (an INFO): the first one,
/// and every one whose profile differs from the last announced.
pub fn announce(last: Option<FxProfile>, now: FxProfile) -> bool {
    last != Some(now)
}

/// Keep `register` (production: `playlist_fx::global()`) on the active set,
/// every `every` (production: [`SYNC_EVERY`]), until shutdown. One INFO
/// when the profile changes (and at the first pass).
pub async fn run(
    pool: SqlitePool,
    register: &'static FxRegister,
    every: Duration,
    mut shutdown: broadcast::Receiver<()>,
) {
    let mut last: Option<FxProfile> = None;
    loop {
        tokio::select! {
            _ = shutdown.recv() => return,
            _ = tokio::time::sleep(every) => {}
        }
        let held = crate::playback::playlist_fx::WRITES.lock().await;
        let outcome = sync(&pool, register).await;
        drop(held);
        if let Some((set, changed)) = outcome
            && announce(last, set.profile)
        {
            info!(
                profile = set.profile.as_str(),
                pp_copies = pp_count(&set),
                playlists = set.playlists.len(),
                changed,
                "playlist sound: the active set"
            );
            last = Some(set.profile);
        }
    }
}

/// `/api/v1/status.audio_fx_profile`, read now (`push` is the caller's).
pub async fn status(pool: &SqlitePool, now_ms: i64) -> FxProfileStatus {
    let mut status = FxProfileStatus {
        active: read_profile(pool).await,
        now_ms,
        ..Default::default()
    };
    match receipt(pool, PROFILE_PP).await {
        Ok(Some(r)) => {
            status.pp_received_at_ms = Some(r.received_at_ms);
            status.pp_from_node = Some(r.from_node);
            status.pp_unmatched = r.unmatched;
        }
        Ok(None) => {}
        Err(e) => warn!(%e, "playlist sound: reading PP's receipt failed"),
    }
    let (local, copies) = (local_playlists(pool).await, copies(pool, PROFILE_PP).await);
    match (local, copies) {
        (Ok(local), Ok(copies)) => {
            status.pp_copies = copies.len();
            // Only once PP's set came: before, no playlist "lacks" a copy.
            if status.pp_received_at_ms.is_some() {
                status.without_pp_copy = local
                    .into_iter()
                    .filter(|p| !copies.iter().any(|c| c.playlist_id == p.id))
                    .map(|p| p.name)
                    .collect();
            }
        }
        (Err(e), _) | (_, Err(e)) => warn!(%e, "playlist sound: reading the copies failed"),
    }
    status
}

#[cfg(test)]
#[path = "playlist_fx_profile_tests.rs"]
mod tests;
