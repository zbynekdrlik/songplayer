//! #414: what plays on program and where, kept for a restart after a crash.
//!
//! The engine loop tells [`PointKeeper`] the point every [`EVERY`]; a task of
//! its own writes a changed one to the setting [`SETTING_PLAYING_POINT`], so
//! the engine never waits for the database. A start by the keeper reads it
//! before the engine plays anything ([`PlaybackEngine::resume_after_crash`]),
//! and the program's first playlist ([`Claim`]):
//!
//! - after the FIRST crash of a row plays on from there, paused if it was;
//! - after a later one steps past that song or item, which may be what ends
//!   the app: a presentation goes to its next item, any other playlist picks
//!   with the song left out. When it is the only one there, it plays again:
//!   a crash is not proven to be its fault, and black is no better.
//!
//! A silent program (paused, or its song ended) never starts to play by
//! itself: the song or item it steps to opens paused, and with none the
//! program stays black until the operator starts something. That holds within
//! one run (`ServerConfig::run`): a planned start ends it.
//!
//! Any other start picks as always.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sp_core::presentation_trim::Part;
use sqlx::SqlitePool;
use tokio::sync::{broadcast, watch};
use tracing::{info, warn};

use super::PlaybackEngine;
use super::engine_play::HeldEnd;
use super::state::{PlayEvent, PlayState};
use crate::playlist::selector::VideoSelector;

/// The setting that holds the point (JSON; `null` = nothing played).
pub const SETTING_PLAYING_POINT: &str = "playing_point";

/// How often the engine tells its point: what is heard twice after a crash.
pub const EVERY: Duration = Duration::from_secs(5);

/// The oldest point, before the crash, whose position is played on from.
const FRESH_MS: i64 = 30_000;

/// What the program's playlist plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayingPoint {
    pub playlist_id: i64,
    pub video_id: i64,
    /// The presentation item it is, if it is one.
    pub item: Option<i64>,
    /// Of the picture it shows.
    pub position_ms: u64,
    pub paused: bool,
    /// Paused by its end, on its last picture: ▶ plays it from its start.
    pub held_end: bool,
    /// It ended or failed and nothing follows: the program is silent.
    pub ended: bool,
}

impl PlayingPoint {
    /// Nothing of it is heard.
    fn silent(self) -> bool {
        self.paused || self.ended
    }

    /// What it plays and whether it is heard, wherever that is.
    fn what(self) -> Self {
        Self {
            position_ms: 0,
            held_end: false,
            ..self
        }
    }
}

/// The setting: a point and when it was true, UTC ms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Stored {
    /// The run it is of (`ServerConfig::run`).
    run: i64,
    at_ms: i64,
    point: PlayingPoint,
}

/// What the program's first playlist does after a crash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Claim {
    PlayOn(PlayingPoint),
    StepPast(PlayingPoint),
}

/// The engine loop's end: its ticks, and the point the writer task reads.
pub struct PointKeeper {
    run: i64,
    ticks: tokio::time::Interval,
    tx: watch::Sender<Option<Stored>>,
}

impl PointKeeper {
    /// The next moment to tell the point.
    pub async fn due(&mut self) {
        self.ticks.tick().await;
    }

    /// The point at `now_ms`, for the writer; "nothing plays" only once.
    pub fn tell(&self, point: Option<PlayingPoint>, now_ms: i64) {
        self.tx.send_if_modified(|kept| {
            let changed = point.is_some() || kept.is_some();
            *kept = point.map(|point| Stored {
                run: self.run,
                at_ms: now_ms,
                point,
            });
            changed
        });
    }

    /// [`tell`](Self::tell) at once when something else plays than was told
    /// last, or it fell silent: a song that ends the app as it opens is known
    /// by then, and one just paused is not played aloud.
    pub fn tell_new(&self, point: Option<PlayingPoint>, now_ms: i64) {
        let told = self.tx.borrow().map(|kept| kept.point.what());
        if point.is_some_and(|point| Some(point.what()) != told) {
            self.tell(point, now_ms);
        }
    }
}

/// Starts the writer task, for the points of `run`.
pub fn start(pool: &SqlitePool, shutdown: &broadcast::Sender<()>, run: i64) -> PointKeeper {
    let (tx, rx) = watch::channel(None);
    tokio::spawn(write_changes(pool.clone(), rx, shutdown.subscribe()));
    let mut ticks = tokio::time::interval(EVERY);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    PointKeeper { run, ticks, tx }
}

async fn write_changes(
    pool: SqlitePool,
    mut points: watch::Receiver<Option<Stored>>,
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

/// The claim after crash `restarted` of a row (`None` = not a start by the
/// keeper), which came at `crashed_at_ms`.
async fn claim_after(
    pool: &SqlitePool,
    restarted: Option<u32>,
    crashed_at_ms: Option<i64>,
    run: i64,
) -> Option<Claim> {
    let crashes = restarted?;
    let Stored {
        run: of_run,
        at_ms,
        point,
    } = stored(pool).await?;
    if of_run != run {
        info!(
            ?point,
            of_run, run, "after a crash: nothing of this run is known"
        );
        // A planned start ends a silence. The song may still be the cause:
        // Loop and a custom playlist start with the same one in each run. An
        // item is only the operator's to start.
        let heard = PlayingPoint {
            paused: false,
            held_end: false,
            ended: false,
            ..point
        };
        return (crashes > 1 && point.item.is_none()).then_some(Claim::StepPast(heard));
    }
    if crashes > 1 {
        // However old: a song that ends the app as it opens may have done so
        // before its point was written, and an older point names it then.
        return Some(Claim::StepPast(point));
    }
    if crashed_at_ms.is_none_or(|crashed| crashed - at_ms > FRESH_MS) {
        info!(
            ?point,
            at_ms, crashed_at_ms, "after a crash: the point is too old to play on from"
        );
        // Its silence still holds, only the position is not known.
        return point.silent().then_some(Claim::PlayOn(PlayingPoint {
            position_ms: 0,
            held_end: false,
            ..point
        }));
    }
    Some(Claim::PlayOn(point))
}

/// The setting; `None` = nothing played, or it cannot be read.
async fn stored(pool: &SqlitePool) -> Option<Stored> {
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
    /// What plays on program now, or ended there; `None` when no playlist is
    /// on, none of its songs played yet, or it waits to try the next one.
    pub fn playing_point(&self) -> Option<PlayingPoint> {
        let playlist_id = self.on_air.owner()?;
        let pp = self.pipelines.get(&playlist_id)?;
        let held_end = pp.held_end == HeldEnd::AtStart;
        let mut ended = false;
        let on = pp.scene_active.load(Ordering::Acquire);
        let (video_id, position_ms, paused) = match (&pp.state, pp.paused_at) {
            (PlayState::Playing { video_id }, _) => (*video_id, pp.cached_position_ms, false),
            // Its ON is still to come and starts a song.
            _ if !on => return None,
            // Its resume point is its start; the picture up is its last one.
            (_, Some((video_id, _))) if held_end => (video_id, pp.cached_position_ms, true),
            (_, Some((video_id, position_ms))) => (video_id, position_ms, true),
            _ => {
                ended = pp.song_over && pp.failures.retry.is_none();
                (pp.current_video_id.filter(|_| ended)?, 0, false)
            }
        };
        Some(PlayingPoint {
            playlist_id,
            video_id,
            item: pp.part.item,
            position_ms,
            paused,
            held_end,
            ended,
        })
    }

    /// Reads what the program is to do after crash `restarted` of a row,
    /// which came at `crashed_at_ms`, in `run`. Before the program starts.
    pub async fn resume_after_crash(
        &mut self,
        restarted: Option<u32>,
        crashed_at_ms: Option<i64>,
        run: i64,
    ) {
        self.claim = claim_after(&self.pool, restarted, crashed_at_ms, run).await;
    }

    /// The program's first ON after a crash, with its `claim`. True =
    /// `playlist_id` is silent as it was and stays so: no scene-on may
    /// follow, it would start a song. False = it plays on, or the scene-on
    /// picks as always. Only a playlist that was on program from the start: a
    /// cut to one later is the operator's, not this crash's.
    pub(super) async fn resumed_silent(&mut self, playlist_id: i64, claim: Option<Claim>) -> bool {
        let first = self.on_air.first_owner();
        let (point, again) = match claim {
            Some(Claim::PlayOn(point)) => (point, true),
            Some(Claim::StepPast(point)) => (point, false),
            None => return false,
        };
        if point.playlist_id != playlist_id || first != Some(playlist_id) {
            return false;
        }
        if point.ended {
            self.stay_silent(point).await;
            return true;
        }
        let mut found = None;
        if again {
            found = self.part_to_resume(&point).await.map(|part| (point, part));
        }
        if found.is_none() {
            found = self.step_past(point).await;
        }
        let found = found.map(|(next, part)| {
            let start_ms = part.trim.start_ms.unwrap_or(0);
            let position_ms = next.position_ms.max(start_ms);
            let next = PlayingPoint {
                position_ms,
                ..next
            };
            (next, part)
        });
        match found {
            Some((next, part)) if point.paused => self.open_paused(next, part).await,
            Some((next, part)) => {
                info!(?next, "after a crash: the program plays on");
                self.handle_play_item(playlist_id, next.video_id, Some(next.position_ms), part)
                    .await;
            }
            None if point.paused => self.stay_silent(point).await,
            None => {}
        }
        point.paused
    }

    /// What follows `point`, from its start, paused if the point was, and how
    /// it plays: a presentation's next item; any other playlist's next song
    /// for a paused point. `None` = there is none, or the scene-on is to pick
    /// that song, which leaves the point's one out.
    async fn step_past(&mut self, point: PlayingPoint) -> Option<(PlayingPoint, Part)> {
        info!(?point, "after a crash: what played is stepped past");
        let pid = point.playlist_id;
        let (item, video_id) = if let Some(item) = point.item {
            let next = crate::presentation::slideshow::item_after(&self.pool, pid, item, true);
            let next = next.await.inspect_err(
                |e| warn!(?point, %e, "after a crash: the next item could not be read"),
            );
            let (item, video_id) = next.ok()??;
            (Some(item), video_id)
        } else {
            let pp = self.pipelines.get_mut(&pid)?;
            pp.failures.run.note_failed(Some(point.video_id));
            if !point.paused {
                return None;
            }
            let avoid = pp.failures.run.avoid(None);
            let next = VideoSelector::select_next(&self.pool, pid, pp.mode, None, &avoid);
            let next = next.await.inspect_err(
                |e| warn!(?point, %e, "after a crash: the next song could not be picked"),
            );
            (None, next.ok()??)
        };
        let next = PlayingPoint {
            video_id,
            item,
            position_ms: 0,
            held_end: false,
            ..point
        };
        let part = self.part_to_resume(&next).await?;
        Some((next, part))
    }

    /// Opens the point's video paused on the picture it showed
    /// (`Pacer::hold_first`), as a pause there left it. Nothing of it is
    /// heard: the Play itself opens it paused.
    async fn open_paused(&mut self, point: PlayingPoint, part: Part) {
        info!(?point, "after a crash: the program is paused");
        let pid = point.playlist_id;
        // Its transition or fade would darken that picture: both start black.
        let shown = Part {
            xfade_ms: 0,
            fade_ms: 0,
            ..part
        };
        self.play_item(pid, point.video_id, Some(point.position_ms), shown, true)
            .await;
        if let Some(pp) = self.pipelines.get_mut(&pid) {
            pp.scene_active.store(true, Ordering::Release);
            pp.part = part;
        }
        self.apply_event(pid, PlayEvent::SceneOff).await;
        if point.held_end {
            self.mark_held_end(pid);
        }
    }

    /// The program is on and plays nothing, as before the crash: no song is
    /// picked, also not when one arrives (`on_video_processed`).
    async fn stay_silent(&mut self, point: PlayingPoint) {
        info!(?point, "after a crash: nothing played, nothing plays");
        let pid = point.playlist_id;
        if let Some(pp) = self.pipelines.get_mut(&pid) {
            pp.scene_active.store(true, Ordering::Release);
            pp.current_video_id = Some(point.video_id);
            pp.song_over = true;
        }
        self.apply_event(pid, PlayEvent::VideosAvailable).await;
        self.wall_after_owner_on(pid, false).await;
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
