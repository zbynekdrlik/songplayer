//! #414: what plays on program and where, kept for a restart after a crash.
//!
//! The engine loop tells [`PointKeeper`] the point every [`EVERY`]; a task of
//! its own writes a changed one to the setting [`SETTING_PLAYING_POINT`], so
//! the engine never waits for the database. A start by the keeper reads it
//! before the engine plays anything ([`PlaybackEngine::resume_after_crash`]),
//! and the program's first ON plays on from there instead of picking a song.
//!
//! Only after the FIRST crash of a row: a song that ends the app itself must
//! not be played again and again. Any other start picks as before.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sp_core::presentation_trim::Part;
use sqlx::SqlitePool;
use tokio::sync::{broadcast, watch};
use tracing::{info, warn};

use super::PlaybackEngine;
use super::state::PlayState;

/// The setting that holds the point (JSON; `null` = nothing played).
pub const SETTING_PLAYING_POINT: &str = "playing_point";

/// How often the engine tells its point: what is heard twice after a crash.
pub const EVERY: Duration = Duration::from_secs(5);

/// What the program's playlist plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayingPoint {
    pub playlist_id: i64,
    pub video_id: i64,
    /// The presentation item it is, if it is one.
    pub item: Option<i64>,
    pub position_ms: u64,
    pub paused: bool,
}

/// The engine loop's end: its ticks, and the point the writer task reads.
pub struct PointKeeper {
    ticks: tokio::time::Interval,
    tx: watch::Sender<Option<PlayingPoint>>,
}

impl PointKeeper {
    /// The next moment to tell the point.
    pub async fn due(&mut self) {
        self.ticks.tick().await;
    }

    pub fn tell(&self, point: Option<PlayingPoint>) {
        self.tx.send_if_modified(|kept| {
            let changed = *kept != point;
            *kept = point;
            changed
        });
    }
}

/// Starts the writer task.
pub fn start(pool: &SqlitePool, shutdown: &broadcast::Sender<()>) -> PointKeeper {
    let (tx, rx) = watch::channel(None);
    tokio::spawn(write_changes(pool.clone(), rx, shutdown.subscribe()));
    let mut ticks = tokio::time::interval(EVERY);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    PointKeeper { ticks, tx }
}

async fn write_changes(
    pool: SqlitePool,
    mut points: watch::Receiver<Option<PlayingPoint>>,
    mut shutdown: broadcast::Receiver<()>,
) {
    loop {
        tokio::select! {
            _ = shutdown.recv() => return,
            changed = points.changed() => if changed.is_err() { return },
        }
        let point = *points.borrow_and_update();
        let Ok(json) = serde_json::to_string(&point) else {
            continue;
        };
        if let Err(e) = crate::db::models::set_setting(&pool, SETTING_PLAYING_POINT, &json).await {
            warn!(%e, "the point the program plays at could not be written");
        }
    }
}

/// The point to play on from after crash `restarted` of a row (`None` = not a
/// start by the keeper).
async fn point_after(pool: &SqlitePool, restarted: Option<u32>) -> Option<PlayingPoint> {
    if restarted != Some(1) {
        return None;
    }
    let stored = match crate::db::models::get_setting(pool, SETTING_PLAYING_POINT).await {
        Ok(stored) => stored?,
        Err(e) => {
            warn!(%e, "the point the program played at could not be read");
            return None;
        }
    };
    serde_json::from_str(&stored).unwrap_or_else(|e| {
        warn!(%e, stored, "the point the program played at is unreadable");
        None
    })
}

impl PlaybackEngine {
    /// What plays on program now; `None` when no playlist does.
    pub fn playing_point(&self) -> Option<PlayingPoint> {
        let playlist_id = self.on_air.owner()?;
        let pp = self.pipelines.get(&playlist_id)?;
        let (video_id, position_ms, paused) = match (&pp.state, pp.paused_at) {
            (PlayState::Playing { video_id }, _) => (*video_id, pp.cached_position_ms, false),
            (_, Some((video_id, position_ms))) => (video_id, position_ms, true),
            _ => return None,
        };
        Some(PlayingPoint {
            playlist_id,
            video_id,
            item: pp.part.item,
            position_ms,
            paused,
        })
    }

    /// Reads where the program is to play on after crash `restarted` of a
    /// row. Before the program starts.
    pub async fn resume_after_crash(&mut self, restarted: Option<u32>) {
        self.resume_point = point_after(&self.pool, restarted).await;
    }

    /// The program's first ON after a crash: `playlist_id` plays on where it
    /// was. True = it was paused there and stays so: no scene-on may follow,
    /// it would start a song. Nothing to resume, or the song is gone: the
    /// scene-on picks as always.
    pub(super) async fn resumed_paused(&mut self, playlist_id: i64) -> bool {
        // Taken by any first ON: a cut elsewhere ends the claim.
        let point = self.resume_point.take();
        let Some(point) = point.filter(|p| p.playlist_id == playlist_id) else {
            return false;
        };
        let Some(part) = self.part_to_resume(&point).await else {
            return false;
        };
        info!(?point, "after a crash: the program plays on where it was");
        if !point.paused {
            self.handle_play_item(playlist_id, point.video_id, Some(point.position_ms), part)
                .await;
            return false;
        }
        let Some(pp) = self.pipelines.get_mut(&playlist_id) else {
            return false;
        };
        pp.scene_active.store(true, Ordering::Release);
        pp.state = PlayState::WaitingForScene;
        pp.current_video_id = Some(point.video_id);
        pp.part = part;
        pp.paused_at = Some((point.video_id, point.position_ms));
        self.broadcast_state(playlist_id);
        true
    }

    /// How the point's video plays; `None` = its item or its file is gone.
    async fn part_to_resume(&self, point: &PlayingPoint) -> Option<Part> {
        let (pid, video) = (point.playlist_id, point.video_id);
        let part = match point.item {
            None => Ok(Some(Part::default())),
            Some(_) => {
                crate::presentation::store::part_of(&self.pool, pid, video, point.item).await
            }
        };
        let paths = crate::db::models::get_song_paths(&self.pool, video).await;
        match (part, paths) {
            (Ok(part), Ok(paths)) => part.filter(|_| paths.is_some()),
            (Err(e), _) | (_, Err(e)) => {
                warn!(?point, %e, "after a crash: what played could not be read");
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "playing_point_tests.rs"]
mod tests;
