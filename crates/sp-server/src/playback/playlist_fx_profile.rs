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
//!
//! #358: under `pp` the set is EDITABLE here. A playlist plays its edit made
//! under `pp` (profile `pp_edit`) when it has one, else PP's copy, else its
//! own row ([`active_set`]); the switch into `pp` drops the edits
//! ([`switch_loads`]), so PP's last stored copy is loaded again.

use std::time::Duration;

use sp_core::audio_fx::PlaylistFx;
use sp_core::audio_fx_profile::{FxProfile, FxProfileStatus, SETTING_AUDIO_FX_PROFILE, profile};
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use tracing::{info, warn};

use crate::db::models_playlist_fx::{all_playlist_fx, presentation_ids};
use crate::db::models_playlist_fx_profiles::{
    PROFILE_PP, PROFILE_PP_EDIT, clear_profile, copies, copy_of, local_playlists,
    pushed_presentation_gain, receipt,
};
use crate::playback::playlist_fx::FxRegister;

/// How often the setting and the sets are read again.
pub const SYNC_EVERY: Duration = Duration::from_secs(2);

/// The sound a playlist plays, and which set it comes from: under `pp` its
/// PP working set (#358: its edit made here, else PP's copy) when it has
/// one, else its own.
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

/// #389: the global presentation gain stored now (0 dB on a failed read,
/// with a WARN: the presentations keep their own volume).
pub async fn read_presentation_gain(pool: &SqlitePool) -> f64 {
    use sp_core::presentation_gain::{SETTING_PRESENTATION_GAIN_DB, gain_db};
    match crate::db::models::get_setting(pool, SETTING_PRESENTATION_GAIN_DB).await {
        Ok(raw) => gain_db(raw.as_deref()),
        Err(e) => {
            warn!(%e, "playlist sound: reading {SETTING_PRESENTATION_GAIN_DB} failed - 0 dB");
            0.0
        }
    }
}

/// #389: the sound the register plays for playlist `id` whose active sound
/// is `fx`: a presentation's with the global gain, any other as it is.
pub fn plays(id: i64, fx: PlaylistFx, presentations: &[i64], global_db: f64) -> PlaylistFx {
    if presentations.contains(&id) {
        sp_core::presentation_gain::with_global(fx, global_db)
    } else {
        fx
    }
}

/// #389 review: the global presentation gain a playlist's sound plays with:
/// PP's (the one its last push carried) on a sound from PP's copy or an
/// edit of it (`copied`, under `pp` only), this node's on any other.
async fn global_gain(pool: &SqlitePool, copied: bool) -> Result<f64, sqlx::Error> {
    if copied {
        pushed_presentation_gain(pool, PROFILE_PP).await
    } else {
        Ok(read_presentation_gain(pool).await)
    }
}

/// #389: [`plays`] for one playlist, its kind and the gain read now (a PUT
/// of its sound under `profile`), as [`active_set`] plays it: under `pp` a
/// playlist PP sent a copy of takes PP's gain (#389 review). A failed read
/// plays `fx` as it is, with a WARN.
pub async fn plays_now(
    pool: &SqlitePool,
    id: i64,
    profile: FxProfile,
    fx: PlaylistFx,
) -> PlaylistFx {
    let read = async {
        let copied = match profile {
            FxProfile::Pp => copy_of(pool, id, PROFILE_PP).await?.is_some(),
            FxProfile::Snv => false,
        };
        Ok::<_, sqlx::Error>((
            presentation_ids(pool).await?,
            global_gain(pool, copied).await?,
        ))
    };
    match read.await {
        Ok((ids, global)) => plays(id, fx, &ids, global),
        Err(e) => {
            warn!(id, %e, "playlist sound: reading the presentations or the gain failed - no global gain");
            fx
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

/// Read the profile and the sets it needs (PP's copies and this node's
/// edits under `pp` only; an edit wins over the copy, #358); a presentation
/// plays it with the global presentation gain (#389): this node's, or PP's
/// (its last push's) on a sound from PP's copy or an edit of it (#389
/// review: PP's set plays with PP's gain, the panels show each own volume).
pub async fn active_set(pool: &SqlitePool) -> Result<ActiveSet, sqlx::Error> {
    let profile = read_profile(pool).await;
    let own = all_playlist_fx(pool).await?;
    let (mut copies, mut edits) = match profile {
        FxProfile::Pp => (
            copies(pool, PROFILE_PP).await?,
            copies(pool, PROFILE_PP_EDIT).await?,
        ),
        FxProfile::Snv => (Vec::new(), Vec::new()),
    };
    let take = |list: &mut Vec<crate::db::models_playlist_fx_profiles::ProfileCopy>, id| {
        list.iter()
            .position(|c| c.playlist_id == id)
            .map(|i| list.swap_remove(i).fx)
    };
    let presentations = presentation_ids(pool).await?;
    let (ours, pps) = (
        global_gain(pool, false).await?,
        global_gain(pool, true).await?,
    );
    let playlists = own
        .into_iter()
        .map(|(id, fx)| {
            let edit = take(&mut edits, id);
            let copy = take(&mut copies, id);
            let global = if copy.is_some() { pps } else { ours };
            let (from, fx) = active_fx(profile, fx, edit.or(copy));
            (id, from, plays(id, fx, &presentations, global))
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

/// #358: whether storing `writes` (a settings PATCH) moves the profile INTO
/// `pp` from another one — that switch loads PP's copy afresh.
pub fn enters_pp(before: FxProfile, writes: &[(String, String)]) -> bool {
    before != FxProfile::Pp
        && writes
            .iter()
            .any(|(k, v)| k == SETTING_AUDIO_FX_PROFILE && profile(Some(v)) == FxProfile::Pp)
}

/// #358: the switch into `pp` drops this node's edits made under `pp`, so
/// every playlist plays PP's last stored copy again (its own row where PP
/// sent none). Called under the write lock, before the setting is stored.
pub async fn switch_loads(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
    let dropped = clear_profile(pool, PROFILE_PP_EDIT).await?;
    info!(
        dropped,
        "playlist sound: switched to PP - PP's copy loaded, edits made under PP dropped"
    );
    Ok(dropped)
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

/// How many playlists play the PP set (PP's copy or an edit of it, #358).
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
                pp_set = pp_count(&set),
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
            match pushed_presentation_gain(pool, PROFILE_PP).await {
                Ok(gain) => status.pp_presentation_gain_db = Some(gain),
                Err(e) => warn!(%e, "playlist sound: reading PP's presentation gain failed"),
            }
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
