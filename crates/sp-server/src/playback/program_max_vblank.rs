//! Each `SP-program-MAX` send at a fixed point of the display refresh Arena
//! renders in (#223 follow-up, 9.10.2026).
//!
//! Resolume Arena renders in the desktop compositor's rhythm (DWM: the
//! PRIMARY display's refresh, 60.000 Hz on SNV — not the wall's own
//! 59.979 Hz vblank, measured, `sp_gpu`'s `vblank.rs`) and takes Spout's
//! shared texture at its own instant in each frame. A send
//! paced on SongPlayer's genlock grid (`program_max_send::MAX_SEND_LEAD`
//! after the offer) drifts against that refresh by a few ppm, so for
//! minutes at a time it lands next to Arena's instant and some pictures
//! show for one refresh instead of two (measured on the wall: bursts of
//! single-refresh pictures, none missed by Arena). An ordinary Spout sender
//! renders in the display's rhythm; MAX now does the same:
//!
//! - `sp_gpu::VblankTracker` measures the primary display's refresh grid
//!   ([`VblankSource`]);
//! - each boundary is sent in a slot of that grid, `vblank + phase` (the
//!   setting `program_max_vblank_phase_ms`, `sp_core::config`);
//! - #251: each boundary is also COMPOSED at a fixed point of that grid,
//!   `vblank + compose phase` (the setting `program_max_compose_phase_ms`),
//!   [`compose_offset`] = K before its send slot. The compose (the 4K
//!   uploads and the blend draw) used to start at the offer, which drifts
//!   against the refresh; for minutes at a time that GPU work landed where
//!   Arena renders and reads Spout, and the wall showed the previous
//!   picture for one refresh (measured on SNV's wall, 15.10.2026, compose
//!   start after the primary's vblank: +10.4 … +15.2 ms 0–2 jumps back a
//!   minute, around the vblank 4–19, +4.4 … +9 ms 7–30);
//! - [`VblankPacer`] keeps each boundary's slot in the SAME relation to its
//!   offer as the last one's while that stays inside the lead window
//!   K … K + one period + [`LEAD_HYSTERESIS`] (K ≥ [`COMPOSE_BUDGET`]; the
//!   floor K keeps the compose instant at or after the offer), so the
//!   30 fps boundaries land on every second refresh. Only when the slow drift between the two
//!   clocks carries the lead out of the window is a new slot picked (a
//!   `slot_repick`: one picture held one refresh more or less, about once
//!   per drift cycle); the hysteresis keeps a step of Arena's clock at the
//!   window's edge from picking back and forth.
//!
//! #448: this holds only where a boundary lasts a whole number of refreshes
//! ([`holds_a_boundary`]). At 165 Hz it lasts 5.5: the slots themselves would
//! make the pictures uneven, so such a display paces nothing.
//!
//! No grid (no tracker, its output stalled, such a rate) → the constant lead
//! (`program_max_send::send_due`) and the compose at once. #243: the
//! tracker also says WHY (`sp_gpu::VblankState`, `max.vblank_state`);
//! [`vblank_log`] decides the one WARN where the output stops ticking and
//! the one INFO where it ticks again.

use std::time::{Duration, Instant};

use sp_gpu::{VblankGrid, VblankState};

use sp_core::genlock::GENLOCK_GRID_FPS;

use crate::playback::program_max_send::send_due;

/// #251: the least time from a boundary's compose to its send: above the
/// compose's measured p99 on SNV (upload ~5–6 ms + draw ~5–9 ms).
pub const COMPOSE_BUDGET: Duration = Duration::from_millis(14);

/// How far past one period the lead may grow before a new slot is picked:
/// above most steps of Arena's clock (#272), so a step there and back picks no
/// slot twice (one picture held long, one short). Replayed on Arena's times of
/// 26.12.2026: over 3 such slips in 14 of 168 takes with 3 ms, in 1 with 7.
pub const LEAD_HYSTERESIS: Duration = Duration::from_millis(7);

/// #251: K, how long before its send slot (phase `send_phase` after a
/// vblank) a boundary is composed (at phase `compose_phase`): from the
/// compose phase forward to the send phase, plus whole periods until it is
/// at least `budget`. Both phases count modulo the period.
pub fn compose_offset(
    period: Duration,
    send_phase: Duration,
    compose_phase: Duration,
    budget: Duration,
) -> Duration {
    let period = period.as_nanos().max(1);
    // `send` is not reduced first: `send % period` would have the
    // equivalent mutant `send + period` under the outer `% period`.
    let gap = (send_phase.as_nanos() + period - compose_phase.as_nanos() % period) % period;
    let short = budget.as_nanos().saturating_sub(gap);
    let k = gap + short.div_ceil(period) * period;
    Duration::from_nanos(u64::try_from(k).unwrap_or(u64::MAX))
}

/// How long a program boundary lasts, ns.
const BOUNDARY_NS: u128 = 1_000_000_000 / GENLOCK_GRID_FPS as u128;

/// #448: whether a boundary lasts a whole number of the grid's refreshes, to
/// less than a tenth of one (59.94 Hz: 2.00; 75 Hz: 2.5; 165 Hz: 5.5).
pub fn holds_a_boundary(grid: &VblankGrid) -> bool {
    let period = grid.period.as_nanos().max(1);
    let over = BOUNDARY_NS % period;
    over.min(period - over) * 10 < period
}

/// The display refresh Arena renders in, as the `program-max` thread reads
/// it.
pub trait VblankSource {
    /// The grid at `now`, or `None` while it is not measured.
    fn grid(&self, now: Instant) -> Option<VblankGrid>;
    /// The output's state at `now` (#243).
    fn state(&self, now: Instant) -> VblankState;
    /// The output it measures (the telemetry's `vblank_output`).
    fn output(&self) -> String;
}

impl VblankSource for sp_gpu::VblankTracker {
    /// `mutants::skip`: one call; off Windows no tracker exists to call it
    /// on (`sp-gpu`'s stub is uninhabited).
    #[cfg_attr(test, mutants::skip)]
    fn grid(&self, now: Instant) -> Option<VblankGrid> {
        sp_gpu::VblankTracker::grid(self, now)
    }

    /// `mutants::skip`: as `grid`.
    #[cfg_attr(test, mutants::skip)]
    fn state(&self, now: Instant) -> VblankState {
        sp_gpu::VblankTracker::state(self, now)
    }

    /// `mutants::skip`: as `grid`.
    #[cfg_attr(test, mutants::skip)]
    fn output(&self) -> String {
        sp_gpu::VblankTracker::output(self).label()
    }
}

/// What a change of the paced output's state logs (#243).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VblankLog {
    /// It turned `not_ticking`: one WARN, the sends go at the constant lead.
    StoppedTicking,
    /// It turned `other_rate` (#448): one INFO, the constant lead too.
    OtherRate,
    /// It left `not_ticking` or `other_rate`: one INFO.
    TicksAgain,
}

/// The log line for the state going from `before` (`None`: none recorded
/// yet) to `now`: only entering and leaving a state that paces nothing
/// (`not_ticking`, `other_rate`) is logged.
pub fn vblank_log(before: Option<VblankState>, now: VblankState) -> Option<VblankLog> {
    use VblankState::{NotTicking, OtherRate};
    match (before, now) {
        (Some(NotTicking), NotTicking) | (Some(OtherRate), OtherRate) => None,
        (_, NotTicking) => Some(VblankLog::StoppedTicking),
        (_, OtherRate) => Some(VblankLog::OtherRate),
        (Some(NotTicking | OtherRate), _) => Some(VblankLog::TicksAgain),
        _ => None,
    }
}

/// How a boundary on the grid went out (the telemetry).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Aligned {
    /// The grid's period.
    pub period: Duration,
    /// Where after the vblank the send started, µs.
    pub phase_us: u64,
    /// #251: where after the vblank the compose started, µs.
    pub compose_phase_us: u64,
    /// #251: the job came after its compose instant: composed at once.
    pub compose_late: bool,
    /// Its slot was picked anew ([`Due::repicked`]).
    pub repicked: bool,
}

/// When a boundary is sent ([`VblankPacer::due`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Due {
    pub at: Instant,
    /// #251: when it is composed, [`compose_offset`] before `at`; `None`
    /// off the grid (composed at once).
    pub compose_at: Option<Instant>,
    /// The last boundary's lead left its window: a new slot was picked.
    pub repicked: bool,
}

/// `t` − `origin`, ns, signed (both measured from the earlier one, so no
/// branch has an equal-instant edge).
fn signed_ns(t: Instant, origin: Instant) -> i128 {
    let earlier = t.min(origin);
    (t - earlier).as_nanos() as i128 - (origin - earlier).as_nanos() as i128
}

/// `at` moved by `ns` (signed).
fn shifted(at: Instant, ns: i128) -> Instant {
    let nanos = |n: i128| Duration::from_nanos(u64::try_from(n.max(0)).unwrap_or(u64::MAX));
    (at + nanos(ns)).checked_sub(nanos(-ns)).unwrap_or(at)
}

/// A grid's slots: `grid.at + phase + k·period`, k any integer.
struct Slots {
    origin: Instant,
    period: i128,
}

impl Slots {
    fn new(grid: &VblankGrid, phase: Duration) -> Self {
        Self {
            origin: grid.at + phase,
            period: (grid.period.as_nanos() as i128).max(1),
        }
    }

    /// The slot nearest `t` (a tie: the later one).
    fn nearest(&self, t: Instant) -> Instant {
        let offset = signed_ns(t, self.origin);
        let k = (2 * offset + self.period).div_euclid(2 * self.period);
        shifted(self.origin, k * self.period)
    }

    /// The first slot at or after `t`.
    fn at_or_after(&self, t: Instant) -> Instant {
        let offset = signed_ns(t, self.origin);
        let k = -((-offset).div_euclid(self.period));
        shifted(self.origin, k * self.period)
    }
}

/// Where `t` lies after the vblank before it: 0 ≤ … < the period.
pub fn phase_after_vblank(grid: &VblankGrid, t: Instant) -> Duration {
    let period = (grid.period.as_nanos() as i128).max(1);
    let phase = signed_ns(t, grid.at).rem_euclid(period);
    Duration::from_nanos(u64::try_from(phase).unwrap_or(0))
}

/// [`phase_after_vblank`] in µs (the telemetry's unit).
pub fn phase_after_vblank_us(grid: &VblankGrid, t: Instant) -> u64 {
    u64::try_from(phase_after_vblank(grid, t).as_micros()).unwrap_or(u64::MAX)
}

/// The slot each boundary is sent in; it remembers the last one's lead.
#[derive(Debug, Default)]
pub struct VblankPacer {
    /// The last boundary on the grid: its due − its offer.
    lead: Option<Duration>,
}

impl VblankPacer {
    /// When the boundary offered at `offered` is sent: on `grid` (phase
    /// `send_phase` after each vblank), in the slot nearest the last lead
    /// while that lies in the lead window, else the first slot from K on
    /// ([`compose_offset`]), and (#251) composed K before it, at phase
    /// `compose_phase`; with no grid, at the constant lead and composed at
    /// once (and the next grid starts afresh).
    pub fn due(
        &mut self,
        offered: Instant,
        grid: Option<VblankGrid>,
        send_phase: Duration,
        compose_phase: Duration,
    ) -> Due {
        let Some(grid) = grid else {
            self.lead = None;
            return Due {
                at: send_due(offered),
                compose_at: None,
                repicked: false,
            };
        };
        let slots = Slots::new(&grid, send_phase);
        let lead_min = compose_offset(grid.period, send_phase, compose_phase, COMPOSE_BUDGET);
        let earliest = offered + lead_min;
        let latest = earliest + grid.period + LEAD_HYSTERESIS;
        if let Some(lead) = self.lead {
            let kept = slots.nearest(offered + lead);
            if kept >= earliest && kept <= latest {
                self.lead = Some(kept - offered);
                return Due {
                    at: kept,
                    compose_at: Some(kept - lead_min),
                    repicked: false,
                };
            }
        }
        let at = slots.at_or_after(earliest);
        let repicked = self.lead.is_some();
        self.lead = Some(at - offered);
        Due {
            at,
            compose_at: Some(at - lead_min),
            repicked,
        }
    }
}

#[cfg(test)]
#[path = "program_max_vblank_tests.rs"]
mod tests;
