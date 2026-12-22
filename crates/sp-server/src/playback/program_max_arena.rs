//! #272: which grid `SP-program-MAX` is paced on: Resolume Arena's own frames
//! where they can be read, else the primary display's refresh — a child
//! module of `program_max.rs` ([`MaxOut::arena`](super::MaxOut)).
//!
//! The phases (`program_max_vblank_phase_ms`, `program_max_compose_phase_ms`,
//! the video side's quiet window) were calibrated in October 2026 with Arena
//! locked to the display's vblank and reading Spout's texture ~8 ms after
//! it. Measured 22.12.2026, it is locked to nothing: its frames pass the
//! display's every ~133 s, and while its read lies near our send the wall
//! judders for 10–50 s. So the grid is made from Arena's own pictures, as
//! wall-bridge's engine sees them arrive (`program_max_arena_poll.rs`,
//! fitted by `program_max_arena_grid.rs`), with its origin where the vblank
//! lay then: an arrival − the setting `program_max_arena_offset_ms`
//! (`sp_core::arena_offset`, its derivation there). Every phase keeps its meaning.
//!
//! The choice is made per boundary ([`ArenaClock::choose`]) on the
//! `program-max` thread, which takes one short lock over a few copied
//! fields; the request, the fit and the statistics run on the poll's task
//! under a lock of their own. The pacer moves to the other grid's nearest
//! slot, so a change moves the lead by at most half a refresh.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use sp_core::arena_offset::DEFAULT_PROGRAM_MAX_ARENA_OFFSET_US;
use sp_gpu::VblankGrid;
use tracing::info;

use super::{MaxOut, Window};
use crate::playback::loop_stats::percentile_ceil;

#[path = "program_max_arena_grid.rs"]
mod grid;
pub use grid::{ArenaGrid, ArrivalGrid};
#[path = "program_max_arena_poll.rs"]
mod poll;
pub use poll::start;

/// The sends kept to measure the arrivals against: 8.5 s at 30/s, more than
/// the 128 pictures one answer holds.
const SENDS_KEPT: usize = 256;

/// The arrivals the sends are measured against are known this well (the
/// engine's pause before the wall's vblank is longer), at their window's
/// middle.
const TOLD_WITHIN: Duration = Duration::from_micros(3_500);

/// The grid a boundary was paced on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridSource {
    /// Arena's own frames.
    Arena,
    /// The primary display's refresh.
    Display,
    /// Neither: the constant lead.
    None,
}

impl GridSource {
    /// The API's word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Arena => "arena",
            Self::Display => "display",
            Self::None => "none",
        }
    }
}

/// A new picture of Arena's, as the engine told it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrival {
    /// The look that found it.
    pub at: Instant,
    /// It came at most this long before.
    pub late: Duration,
}

/// What the last request to wall-bridge's engine gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// Not asked yet.
    NotAsked,
    /// Arena's arrivals.
    Ok,
    /// No answer in time: no wall-bridge on this PC, or it restarts.
    Unreachable,
    /// 404, or arrivals without `late_max_us`: an engine before 0.2.34.
    Old,
    /// It reads another sender than Arena's output.
    OtherSender,
    /// Not the answer's shape, or not this PC's counter.
    BadAnswer,
}

impl Engine {
    /// The API's word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotAsked => "not_asked",
            Self::Ok => "ok",
            Self::Unreachable => "unreachable",
            Self::Old => "old",
            Self::OtherSender => "other_sender",
            Self::BadAnswer => "bad_answer",
        }
    }
}

/// `GET /api/v1/program` → `max.arena`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ArenaStatus {
    /// The grid the last boundary was paced on: `arena`, `display`, or
    /// `none` (the constant lead, or no boundary yet).
    pub grid: &'static str,
    /// [`Engine`]: what wall-bridge's engine last answered.
    pub engine: &'static str,
    /// The setting `program_max_arena_offset_ms`, µs; `None`: `off`.
    pub offset_us: Option<u64>,
    /// The age of the newest arrival, ms; `None` before one.
    pub arrival_age_ms: Option<u64>,
    /// Arena's measured refresh period, ns; 0 until it is measured.
    pub period_ns: u64,
    /// From a send to Arena's next arrival instant, µs (modulo its period),
    /// over the last arrivals known to [`TOLD_WITHIN`] on this grid and offset: MEASURED, not the
    /// setting. 0 with none. Low values are the ones near Arena's read.
    pub send_to_arrival_us_p1: u64,
    pub send_to_arrival_us_p50: u64,
    pub send_to_arrival_us_p99: u64,
    /// Steps of Arena's clock followed at once.
    pub steps: u64,
    /// Times the sends went over to Arena's grid or left it.
    pub source_changes: u64,
}

/// What the `program-max` thread shares with the poll.
struct Shared {
    published: Option<ArenaGrid>,
    /// `None`: `off`, the display paces.
    offset: Option<Duration>,
    engine: Engine,
    /// The last boundary's source.
    used: Option<GridSource>,
    changes: u64,
    /// The last sends on this source and offset, oldest first.
    sends: VecDeque<Instant>,
}

/// The poll's side.
#[derive(Default)]
struct Measured {
    tracker: ArrivalGrid,
    newest: Option<Instant>,
    distances: Window,
    /// The source and offset the distances are of.
    of: Option<(Option<GridSource>, Option<Duration>)>,
}

/// Arena's frames as the pacing uses them; one per process.
pub struct ArenaClock {
    shared: Mutex<Shared>,
    measured: Mutex<Measured>,
}

impl Default for ArenaClock {
    fn default() -> Self {
        Self {
            shared: Mutex::new(Shared {
                published: None,
                offset: Some(Duration::from_micros(DEFAULT_PROGRAM_MAX_ARENA_OFFSET_US)),
                engine: Engine::NotAsked,
                used: None,
                changes: 0,
                sends: VecDeque::new(),
            }),
            measured: Mutex::default(),
        }
    }
}

/// From the last of `sends` at or before `arrival` to it, modulo `period`,
/// µs; `None` with no such send.
fn send_to_arrival_us(
    sends: &VecDeque<Instant>,
    arrival: Instant,
    period: Duration,
) -> Option<u64> {
    let send = sends.iter().rev().find(|send| **send <= arrival)?;
    let ns = (arrival - *send).as_nanos() % period.as_nanos();
    u64::try_from(ns / 1_000).ok()
}

impl ArenaClock {
    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn measured(&self) -> MutexGuard<'_, Measured> {
        self.measured.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Apply `program_max_arena_offset_ms` (`None`: `off`); returns whether it changed.
    pub fn set_offset_us(&self, us: Option<u64>) -> bool {
        let mut shared = self.shared();
        let offset = us.map(Duration::from_micros);
        let changed = shared.offset != offset;
        if changed {
            shared.offset = offset;
            shared.sends.clear();
        }
        changed
    }

    /// The `program-max` thread, at each boundary: the grid it is paced on
    /// at `now`, Arena's while it may be used, else `display`'s.
    pub fn choose(&self, display: Option<VblankGrid>, now: Instant) -> Option<VblankGrid> {
        let mut shared = self.shared();
        let offset = shared.offset;
        let arena = shared
            .published
            .filter(|grid| now <= grid.until)
            .and_then(|grid| {
                let at = grid.line.at.checked_sub(offset?)?;
                Some(VblankGrid { at, ..grid.line })
            });
        let (grid, source) = match (arena, display) {
            (Some(arena), _) => (Some(arena), GridSource::Arena),
            (None, Some(display)) => (Some(display), GridSource::Display),
            (None, None) => (None, GridSource::None),
        };
        let before = shared.used.replace(source);
        if before != Some(source) {
            shared.sends.clear();
        }
        // The display's own comings and goings are no news (#272).
        let arenas = |before: &GridSource| [*before, source].contains(&GridSource::Arena);
        let changed = before.filter(|before| *before != source && arenas(before));
        shared.changes += u64::from(changed.is_some());
        let engine = shared.engine;
        drop(shared);
        if let Some(before) = changed {
            log_change(before, source, engine);
        }
        grid
    }

    /// The `program-max` thread: a MAX send started at `at`.
    pub fn sent(&self, at: Instant) {
        let mut shared = self.shared();
        shared.sends.push_back(at);
        if shared.sends.len() > SENDS_KEPT {
            shared.sends.pop_front();
        }
    }

    /// The poll: Arena's arrivals, oldest first (known ones among them).
    pub fn heard(&self, arrivals: &[Arrival]) {
        let mut measured = self.measured();
        let measured = &mut *measured;
        let (sends, of) = {
            let shared = self.shared();
            (shared.sends.clone(), (shared.used, shared.offset))
        };
        if measured.of.replace(of) != Some(of) {
            measured.distances = Window::default();
        }
        for &Arrival { at, late } in arrivals {
            if measured.newest.is_some_and(|newest| at <= newest) {
                continue;
            }
            measured.newest = Some(at);
            measured.tracker.observe(at, late);
            let period = measured.tracker.period();
            let came = at.checked_sub(late / 2).filter(|_| late < TOLD_WITHIN);
            let distance = came.and_then(|came| send_to_arrival_us(&sends, came, period));
            if let Some(us) = distance {
                measured.distances.push(us);
            }
        }
        let published = measured.tracker.grid();
        let mut shared = self.shared();
        shared.published = published;
        drop(shared);
        self.answered(Engine::Ok);
    }

    /// The poll: no arrivals of Arena, and why. The grid runs out by itself.
    pub fn silent(&self, engine: Engine) {
        self.answered(engine);
    }

    /// Keep what the engine answered; one line when it is news. A PC without
    /// an engine (no answer from the first request on) has none.
    fn answered(&self, engine: Engine) {
        let before = std::mem::replace(&mut self.shared().engine, engine);
        let absent = (before, engine) == (Engine::NotAsked, Engine::Unreachable);
        if before != engine && !absent {
            log_answer(before, engine);
        }
    }

    /// Tests: the sends kept.
    #[cfg(test)]
    pub(crate) fn shared_sends(&self) -> Vec<Instant> {
        self.shared().sends.iter().copied().collect()
    }

    /// The telemetry.
    pub fn status(&self, now: Instant) -> ArenaStatus {
        let (used, engine, offset, source_changes) = {
            let shared = self.shared();
            (shared.used, shared.engine, shared.offset, shared.changes)
        };
        let (distances, newest, period, steps) = {
            let measured = self.measured();
            let tracker = &measured.tracker;
            let period = tracker.measured().then(|| tracker.period());
            (
                measured.distances.clone(),
                measured.newest,
                period,
                tracker.steps(),
            )
        };
        let age = newest.map(|at| now.saturating_duration_since(at).as_millis());
        ArenaStatus {
            grid: used.unwrap_or(GridSource::None).as_str(),
            engine: engine.as_str(),
            offset_us: offset.map(|o| u64::try_from(o.as_micros()).unwrap_or(u64::MAX)),
            arrival_age_ms: age.map(|ms| u64::try_from(ms).unwrap_or(u64::MAX)),
            period_ns: period.map_or(0, |p| u64::try_from(p.as_nanos()).unwrap_or(u64::MAX)),
            send_to_arrival_us_p1: percentile_ceil(&distances.0, 1),
            send_to_arrival_us_p50: distances.p50(),
            send_to_arrival_us_p99: distances.p99(),
            steps,
            source_changes,
        }
    }
}

/// The one line per change of source. `mutants::skip`: it only logs.
#[cfg_attr(test, mutants::skip)]
fn log_change(before: GridSource, now: GridSource, engine: Engine) {
    info!(
        from = before.as_str(),
        to = now.as_str(),
        engine = engine.as_str(),
        "program max: the sends follow another grid"
    );
}

/// The one line per change of the engine's answer. `mutants::skip`: it only
/// logs, and the tests read the line itself.
#[cfg_attr(test, mutants::skip)]
fn log_answer(before: Engine, now: Engine) {
    info!(
        from = before.as_str(),
        to = now.as_str(),
        "program max: wall-bridge's engine answers otherwise"
    );
}

#[cfg(test)]
#[path = "program_max_arena_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "program_max_arena_tests_sim.rs"]
mod tests_sim;
