//! #272: Resolume Arena's own frame grid, fitted from the instants its new
//! pictures arrived (`program_max_arena.rs` reads them from wall-bridge) — a
//! child module of `program_max_arena.rs`. Pure.
//!
//! Arena presents at its own rate (59.993 Hz on average on resolume-snv against
//! the display's 60.0005, 22.12.2026), with a p99 jitter of 2.3 ms and steps
//! of one to several ms, many seconds apart; and it has a new picture only
//! every second frame, or none while the picture stands. [`ArrivalGrid`]
//! follows it:
//!
//! - each arrival is a window, and a soft one (the engine's GPU copy can
//!   end after the look it is told by): the engine looks at Arena's texture every
//!   ~2 ms, so the picture came some time in the `late` before the look
//!   that found it, up to ~6 ms where the engine pauses before the WALL's
//!   vblank. No window is an instant, and none is dropped for being wide:
//!   what is left would lean away from the pause;
//! - [`PhaseFilter`] keeps how likely each phase of Arena's refresh is
//!   ([`BINS`] of ~0.1 ms). Every window multiplies the phases it covers;
//!   between two the likelihood spreads by Arena's wandering, and a small
//!   part of it anywhere, for a step. So a narrow window counts more than a
//!   wide one, a single late picture moves nothing, a step wins within
//!   ~0.5 s, and through the engine's pause (15–28 s a pass) the grid stays
//!   where the windows on both sides of it left it;
//! - the grid follows the mean phase after every picture, while the
//!   likelihood is gathered around one ([`CERTAIN`]) and most of the last
//!   pictures came where it was ([`FITTING`]): an Arena at another rate
//!   makes no grid;
//! - the period is the least-squares slope over the grid's own lines of the
//!   last [`FIT_SPAN_NS`], steps included (they are part of Arena's rate), from
//!   [`FIRST_FIT_NS`] on. It only matters while nothing arrives;
//! - with no new picture (a still picture, no engine) the grid runs on for
//!   [`HOLD_NS`]. By the nominal period, 117 ppm off, that is 0.9 ms; by a
//!   measured one with a step of 5 ms in the middle of its first
//!   [`FIRST_FIT_NS`] (the slope is off by 1.5 · step / span at most) 2.0 ms:
//!   less than the 2.2 ms the sends may come nearer to Arena's read (5.7 ms
//!   before it, 3.5 at least). Longer would be a guess however long the fit:
//!   on the recording of 22.12.2026 Arena's own steps leave a median error
//!   of ~1.6 ms after 7.5 s and any phase at all after 30 s;
//! - a grid that ran out starts anew, with its period: usable after
//!   ~0.5 s of pictures.

use std::collections::VecDeque;
use std::f64::consts::TAU;
use std::time::{Duration, Instant};

use sp_gpu::VblankGrid;

const MS: f64 = 1e6;
const S: f64 = 1e9;

/// The refresh the arrivals are read with before their own rate is
/// measured: 60 Hz, ns.
pub const NOMINAL_PERIOD_NS: f64 = S / 60.0;
/// The refresh the phase is counted by: Arena's mean one, resolume-snv
/// 22.12.2026. Another Arena drifts through it, which the filter follows.
const FRAME_NS: f64 = S / 59.993;
/// The phases told apart, and how wide one is.
const BINS: usize = 160;
const BIN_NS: f64 = FRAME_NS / BINS as f64;
/// A window's edges are this soft: Arena's jitter from picture to picture
/// and the varying part of the engine's copy.
const EDGE_NS: f64 = 0.5 * MS;
/// The part of the pictures that may come at any phase.
const STRAY: f64 = 0.05;
/// What the likelihood does in [`PER_NS`] (one picture's time) without a
/// picture: [`SPREAD`] of a bin goes to each neighbour (σ 0.05 ms), [`JUMP`]
/// of all of it anywhere. In a long pause at most [`SPREAD_MAX`] and all.
const PER_NS: f64 = 33.0 * MS;
const SPREAD: f64 = 0.115;
const SPREAD_MAX: f64 = 0.45;
const JUMP: f64 = 0.002;
/// The grid follows a likelihood gathered this well: 1 is one phase, 0 is
/// any; two phases 4 ms apart give 0.73.
const CERTAIN: f64 = 0.8;
/// A picture whose window held less of the likelihood than this came where
/// none was expected. On the recording of 22.12.2026: 2 %.
const EXPECTED: f64 = 0.1;
/// Of the last [`FIT_OVER`] pictures or so, this part must have come where
/// expected. On the recording at least 0.72, a step among them; pictures on
/// two phases in turn give 0.5, on many 0. It begins at 0, so a new grid
/// takes 15 pictures or a few more: ~0.5 s at 30/s.
const FITTING: f64 = 0.6;
const FIT_OVER: f64 = 16.0;
/// A move this large at one picture is counted as a step of Arena's clock.
pub const STEP_NS: f64 = 2.0 * MS;
/// The grid's line enters the period's fit this often.
const FIT_EVERY_NS: f64 = 0.5 * S;
/// How far back the period is fitted, and the span the first one needs.
pub const FIT_SPAN_NS: f64 = 120.0 * S;
pub const FIRST_FIT_NS: f64 = 30.0 * S;
/// How long the grid runs on without a picture (the module doc).
pub const HOLD_NS: f64 = 8.0 * S;
/// A window this long says nothing about the phase: half a refresh.
pub const LATE_MAX: Duration = Duration::from_millis(8);
/// None is taken as narrower.
const LATE_MIN_NS: f64 = 0.5 * MS;

/// `x` less the nearest whole number of `period`s: −period/2 … period/2.
fn fold(x: f64, period: f64) -> f64 {
    x - (x / period).round() * period
}

/// How likely each phase of Arena's refresh is (the module doc).
#[derive(Debug)]
struct PhaseFilter {
    /// Adds up to 1.
    likely: [f64; BINS],
}

impl Default for PhaseFilter {
    fn default() -> Self {
        Self {
            likely: [1.0 / BINS as f64; BINS],
        }
    }
}

impl PhaseFilter {
    /// `ns` passed.
    fn elapse(&mut self, ns: f64) {
        let pictures = ns / PER_NS;
        let spread = (SPREAD * pictures).min(SPREAD_MAX);
        let jump = (JUMP * pictures).min(1.0);
        let was = self.likely;
        for (i, likely) in self.likely.iter_mut().enumerate() {
            let sides = was[(i + 1) % BINS] + was[(i + BINS - 1) % BINS];
            let stays = was[i] * (1.0 - 2.0 * spread) + sides * spread;
            *likely = stays * (1.0 - jump) + jump / BINS as f64;
        }
    }

    /// A picture came between `from` and `to`; returns how likely that was.
    fn picture(&mut self, from: f64, to: f64) -> f64 {
        let (middle, half) = ((from + to) / 2.0, (to - from) / 2.0);
        let stray = STRAY * (to - from) / FRAME_NS;
        let below = |x: f64| 1.0 / (1.0 + (-x / EDGE_NS).exp());
        let mut sum = 0.0;
        for (i, likely) in self.likely.iter_mut().enumerate() {
            let off = fold((i as f64 + 0.5) * BIN_NS - middle, FRAME_NS);
            *likely *= below(off + half) - below(off - half) + stray;
            sum += *likely;
        }
        for likely in &mut self.likely {
            *likely /= sum;
        }
        sum
    }

    /// The mean phase, ns, and how gathered the likelihood is around it.
    fn phase(&self) -> (f64, f64) {
        let (mut sin, mut cos) = (0.0, 0.0);
        for (i, likely) in self.likely.iter().enumerate() {
            let angle = (i as f64 + 0.5) / BINS as f64 * TAU;
            sin += likely * angle.sin();
            cos += likely * angle.cos();
        }
        (sin.atan2(cos) / TAU * FRAME_NS, sin.hypot(cos))
    }
}

/// The least-squares slope of `samples` (index, time): the period.
fn slope(samples: &VecDeque<(i64, f64)>) -> f64 {
    let n = samples.len() as f64;
    let k_mean = samples.iter().map(|&(k, _)| k as f64).sum::<f64>() / n;
    let (mut kk, mut kt) = (0.0, 0.0);
    for &(k, t) in samples {
        let dk = k as f64 - k_mean;
        kk += dk * dk;
        kt += dk * t;
    }
    kt / kk
}

/// Arena's grid as measured: `line.at` is an arrival instant, every
/// `line.at + k·period` one; it may be used until `until`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArenaGrid {
    pub line: VblankGrid,
    pub until: Instant,
}

/// The tracker (the module doc). Times are ns since the first arrival.
#[derive(Debug)]
pub struct ArrivalGrid {
    base: Option<Instant>,
    last: Option<f64>,
    filter: PhaseFilter,
    /// The part of the last pictures that came where it expected them.
    fitting: f64,
    period: f64,
    /// Whether it was measured.
    measured: bool,
    /// A grid line: its refresh index and time.
    line: Option<(i64, f64)>,
    /// The last picture the grid was sure at; `None`: it is not usable.
    seen: Option<f64>,
    /// Its lines for the fit, with their refresh index.
    samples: VecDeque<(i64, f64)>,
    steps: u64,
}

impl Default for ArrivalGrid {
    fn default() -> Self {
        Self {
            base: None,
            last: None,
            filter: PhaseFilter::default(),
            fitting: 0.0,
            period: NOMINAL_PERIOD_NS,
            measured: false,
            line: None,
            seen: None,
            samples: VecDeque::new(),
            steps: 0,
        }
    }
}

impl ArrivalGrid {
    /// Take an arrival, found `at` and come up to `late` before; one not
    /// after the last is known already.
    pub fn observe(&mut self, at: Instant, late: Duration) {
        let base = *self.base.get_or_insert(at);
        let t = at.saturating_duration_since(base).as_nanos() as f64;
        if self.last.is_some_and(|last| t <= last) {
            return;
        }
        if self.seen.is_some_and(|seen| t - seen > HOLD_NS) {
            self.seen = None;
            self.line = None;
            self.samples.clear();
            self.filter = PhaseFilter::default();
            self.fitting = 0.0;
        }
        let since = t - self.last.replace(t).unwrap_or(t);
        self.filter.elapse(since);
        if late > LATE_MAX {
            return;
        }
        let from = t - (late.as_nanos() as f64).max(LATE_MIN_NS);
        let expected = (self.filter.picture(from, t) / EXPECTED).floor().min(1.0);
        self.fitting += (expected - self.fitting) / FIT_OVER;
        let (phase, gathered) = self.filter.phase();
        if gathered >= CERTAIN && self.fitting >= FITTING {
            self.place(t + fold(phase - t, FRAME_NS), t);
        }
    }

    /// The grid's line nearest the picture found at `now` is `phase`.
    fn place(&mut self, phase: f64, now: f64) {
        let (k, off) = self.line.map_or((0, 0.0), |(k, line)| {
            let refreshes = ((phase - line) / self.period).round();
            (k + refreshes as i64, fold(phase - line, self.period))
        });
        self.steps += ((off.abs() / STEP_NS) as u64).min(1);
        self.line = Some((k, phase));
        self.seen = Some(now);
        self.fit(k, phase);
    }

    /// Add a line to the fit and measure the period, once the span is long
    /// enough.
    fn fit(&mut self, k: i64, phase: f64) {
        let since = self.samples.back().map(|s| phase - s.1);
        if since.is_none_or(|since| since >= FIT_EVERY_NS) {
            self.samples.push_back((k, phase));
        }
        self.samples.retain(|s| phase - s.1 <= FIT_SPAN_NS);
        let span = phase - self.samples.front().map_or(phase, |s| s.1);
        if span >= FIRST_FIT_NS {
            self.period = slope(&self.samples);
            self.measured = true;
        }
    }

    /// The grid, once it is sure of the phase; it says how long it may be used.
    pub fn grid(&self) -> Option<ArenaGrid> {
        let (base, seen, (_, line)) = (self.base?, self.seen?, self.line?);
        let after = |ns: f64| base + Duration::from_nanos(ns.max(0.0).round() as u64);
        Some(ArenaGrid {
            line: VblankGrid {
                at: after(line),
                period: self.period(),
            },
            until: after(seen + HOLD_NS),
        })
    }

    /// Arena's refresh period (60 Hz until it is measured).
    pub fn period(&self) -> Duration {
        Duration::from_nanos(self.period.round() as u64)
    }

    /// Whether the period was measured.
    pub fn measured(&self) -> bool {
        self.measured
    }

    /// Steps of Arena's clock the grid followed.
    pub fn steps(&self) -> u64 {
        self.steps
    }
}

#[cfg(test)]
#[path = "program_max_arena_grid_tests.rs"]
pub(super) mod tests;
