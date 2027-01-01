//! The ONE switch path of a cut (#221 L4a, design record 5873773896 §1c):
//! `POST /api/v1/program/cut {"source"}` — the dashboard's Program control
//! and every controller on SongPlayer's API (#410: Companion's module) —
//! switches `SP-program` to a SOURCE, decided from SongPlayer's own
//! playlists, never from cg OBS's scene items.
//!
//! One switch at a time, in arrival order: the bus's `switch_order` lock is
//! held for the whole switch (the catalog read, the persist and the cut), so
//! two cuts never interleave their persist and their cut.
//!
//! - A playlist is cut with its catalog scene (`scene_catalog`, one
//!   `get_active_playlists` read).
//! - ROZHODNUTÉ 6022247729: a playlist whose catalog names no scene
//!   (inactive, or no / a shared NDI output name) is REFUSED ([`cut_scene`],
//!   409): every consumer takes `SP-program`, so such a cut would black them
//!   all at once. [`refused_sources`] lists those playlists by the same rule
//!   for the dashboard, which disables their buttons.
//! - #450: the sound may be chosen apart from the picture ([`held_after`]).
//! - -3 ("Zdieľanie NB") is cut with no scene (the resolver names it); -2
//!   (Blank, #245) with the scene `Blank`.
//!
//! None tells cg OBS anything (#221 B4 step 6: no mirror). #410 deleted the
//! #213 obs-websocket facade's scene presses (`switch_scene`, the manual
//! scene's forward to cg OBS, #327's park on cg OBS's "Blank") and the cut
//! record it served (`remote.last_remote_cut`).

use serde::Serialize;
use sp_core::config::{PROGRAM_BLANK_ID, PROGRAM_BLANK_LABEL, PROGRAM_SHARE_ID};
use sp_core::shell::PRESENTATION_KIND;
use sqlx::SqlitePool;
use tracing::{info, warn};

use crate::playback::program_bus::{Change, ProgramBus, ProgramStatus, persist_and_change};
use crate::playback::scene_catalog::{SceneCatalog, load_catalog};

/// The reasons a cut to a playlist is refused (#221 ROZHODNUTÉ 6022247729):
/// an INACTIVE playlist (it has no output, so SP-program — and every
/// consumer of it — would carry black), and an active one whose catalog
/// names no scene. ONE vocabulary with the dashboard's texts, in sp-core.
pub use sp_core::program_refusal::{NO_SCENE, PLAYLIST_INACTIVE};

/// Why a cut to a playlist is refused (409, #221 ROZHODNUTÉ 6022247729).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The playlist is inactive.
    Inactive,
    /// The playlist is active, but its catalog names no scene.
    NoScene,
}

impl Refusal {
    /// The reason code ([`PLAYLIST_INACTIVE`] / [`NO_SCENE`]).
    pub fn reason(self) -> &'static str {
        match self {
            Self::Inactive => PLAYLIST_INACTIVE,
            Self::NoScene => NO_SCENE,
        }
    }

    /// The reason in words: the 409 body's `error` (and the refusal WARN).
    pub fn message(self) -> &'static str {
        match self {
            Self::Inactive => {
                "the playlist is inactive: it has no output, so a cut would put black on SP-program and every consumer of it"
            }
            Self::NoScene => {
                "the playlist names no scene (no NDI output name, or one another active playlist shares), so it cannot go on SP-program"
            }
        }
    }
}

/// The scene a cut to playlist `pid` is published with, or why it is
/// refused: inactive (not in the catalog of the active playlists), or active
/// with no scene. The ONE rule of [`switch_program`] and [`refused_sources`].
pub fn cut_scene(catalog: &SceneCatalog, pid: i64) -> Result<&str, Refusal> {
    match catalog.scene_of(pid) {
        Some(scene) => Ok(scene),
        None if catalog.is_active(pid) => Err(Refusal::NoScene),
        None => Err(Refusal::Inactive),
    }
}

/// What a cut ([`switch_program`]) could not do.
#[derive(Debug)]
pub enum SourceError {
    /// The playlist cannot go on program; nothing cut.
    Refused(Refusal),
    /// Reading the playlists or persisting the source failed; nothing cut.
    Store(sqlx::Error),
}

/// A playlist a cut refuses now (`cut_refused` on both program answers).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RefusedSource {
    pub source: i64,
    /// [`PLAYLIST_INACTIVE`] or [`NO_SCENE`].
    pub reason: &'static str,
}

/// Every playlist a cut refuses now, in id order: the switch's own catalog
/// read plus the playlists' ids, decided by [`cut_scene`]. Two reads, not
/// one snapshot: a playlist (de)activated between them is listed wrongly for
/// one dashboard poll at most; the cut itself always decides from its own
/// read under the `switch_order`.
pub async fn refused_sources(pool: &SqlitePool) -> Result<Vec<RefusedSource>, sqlx::Error> {
    let catalog = load_catalog(pool).await?;
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM playlists ORDER BY id")
        .fetch_all(pool)
        .await?;
    Ok(ids
        .into_iter()
        .filter_map(|source| {
            let refusal = cut_scene(&catalog, source).err()?;
            Some(RefusedSource {
                source,
                reason: refusal.reason(),
            })
        })
        .collect())
}

/// What `POST /api/v1/program/cut` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ask {
    /// The source to cut to; `None` = the picture stays.
    pub source: Option<i64>,
    pub sound: AskSound,
}

/// #450: what a switch does with the sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskSound {
    /// Not named: the rule ([`held_after`]).
    ByRule,
    /// The sound follows the picture.
    Follow,
    /// The sound of this playlist, held.
    Hold(i64),
}

/// #450: the sound held after a switch, `held` before it. Not named, it
/// stays held only when the picture stays or goes to a presentation (photos
/// under music); any other source brings its own sound.
pub fn held_after(ask: Ask, held: Option<i64>, to_presentation: bool) -> Option<i64> {
    match ask.sound {
        AskSound::Hold(sound) => Some(sound),
        AskSound::Follow => None,
        AskSound::ByRule => held.filter(|_| ask.source.is_none() || to_presentation),
    }
}

/// Switch `SP-program` (`POST /api/v1/program/cut`, which validated the
/// sources: known playlists, the share while a sharer is connected, or
/// Blank), under the bus's `switch_order`:
/// - a playlist is cut, published with its catalog scene;
/// - one whose catalog names no scene is REFUSED ([`cut_scene`]: inactive,
///   or no / a shared NDI output name; #221 ROZHODNUTÉ 6022247729), and
///   #450 so is its sound alone;
/// - -3 ("Zdieľanie NB") is cut with no scene, which the resolver names;
/// - -2 (Blank, #245) is cut with the scene `Blank`;
/// - #450: the sound goes where [`held_after`] says.
///
/// cg OBS is told nothing. Returns the program state of THIS switch (a later
/// one may already run when the caller reads the bus). `Err` when it is
/// refused, or the playlists could not be read or the choice could not be
/// persisted: then nothing was switched.
pub async fn switch_program(
    pool: &SqlitePool,
    bus: &ProgramBus,
    ask: Ask,
) -> Result<ProgramStatus, SourceError> {
    let _order = bus.switch_order().lock().await;
    let catalog = load_catalog(pool).await.map_err(unread)?;
    let picture = match ask.source {
        None => None,
        // #360: the screen share has no catalog scene.
        Some(PROGRAM_SHARE_ID) => Some((PROGRAM_SHARE_ID, None)),
        Some(PROGRAM_BLANK_ID) => Some((PROGRAM_BLANK_ID, Some(PROGRAM_BLANK_LABEL.to_string()))),
        Some(pid) => Some((pid, Some(allowed(&catalog, pid)?.to_string()))),
    };
    if let AskSound::Hold(pid) = ask.sound {
        allowed(&catalog, pid)?;
    }
    let to_presentation = match ask.source {
        Some(pid) => is_presentation(pool, pid).await.map_err(unread)?,
        None => false,
    };
    let sound = held_after(ask, bus.on_air_now().sound, to_presentation);
    let change = Change { picture, sound };
    match persist_and_change(pool, bus, change.clone()).await {
        Ok(status) => {
            info!(
                ?change,
                cut_boundary_100ns = ?status.cut_boundary_100ns,
                "program switch: SP-program switched"
            );
            Ok(status)
        }
        Err(e) => {
            warn!(?change, %e, "program switch: persisting it failed — nothing switched");
            Err(SourceError::Store(e))
        }
    }
}

/// The playlists could not be read.
fn unread(e: sqlx::Error) -> SourceError {
    warn!(%e, "program switch: reading the playlists failed — SP-program unchanged");
    SourceError::Store(e)
}

/// [`cut_scene`], its refusal logged.
fn allowed(catalog: &SceneCatalog, source: i64) -> Result<&str, SourceError> {
    cut_scene(catalog, source).map_err(|refusal| {
        warn!(
            source,
            reason = refusal.reason(),
            "program switch: this playlist is refused ({}) — SP-program unchanged",
            refusal.message()
        );
        SourceError::Refused(refusal)
    })
}

async fn is_presentation(pool: &SqlitePool, pid: i64) -> Result<bool, sqlx::Error> {
    let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM playlists WHERE id = ?")
        .bind(pid)
        .fetch_optional(pool)
        .await?;
    Ok(kind.as_deref() == Some(PRESENTATION_KIND))
}

#[cfg(test)]
#[path = "program_switch_tests.rs"]
mod tests;
