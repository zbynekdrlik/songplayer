//! Scene transitions on `SP-program` (#215, B5 of EPIC #174): the PURE layer.
//!
//! A program cut is a transition WINDOW on the genlock grid (design record
//! #215 comment 5853036223, Approach 1). After a cut from `from` to `to` on
//! boundary `start`, `to` owns every boundary from `start` on, as before (#209),
//! and `from` ALSO contributes to the `n` boundaries `[start, end)`. On each of
//! them the program bus assembles both sources' pairs and the `SP-program`
//! sender emits ONE mixed pair:
//!
//! - **audio**: an equal-power crossfade, `a = a_from·cos θ + a_to·sin θ`, with
//!   θ running 0 → π/2 continuously over all `n × 1600` samples of the window
//!   ([`crossfade_gains`]), so the gain never steps at a boundary edge;
//! - **video**: a per-pixel linear blend of the two pictures at the
//!   boundary's midpoint fraction α = (k + ½)/n, in Q8 ([`weight_q8`]). The
//!   compositor draws it (`program_max.rs`: `MaxJob::Fade`), each picture
//!   fitted into the target first (aspect kept, centred), so the picture
//!   dissolves whatever the catalog's resolutions (#215 addendum A);
//! - a side that is missing on a boundary (its source stalled past the fill
//!   grace) is the standby: the black picture and silence. There is never a
//!   hole.
//!
//! A Cut is a window of zero boundaries: nothing is mixed, so its output is
//! exactly the #209 hard cut.
//!
//! **The cue gate (#215 addendum B2).** A fade does not start on the cut
//! boundary: it waits ([`Cue::Waiting`]) for the incoming source's first
//! LIVE pair (`SubmitJob::live`: a decoder frame with its song audio, never a
//! paced-output fill, a pre-roll black or a paused frozen picture), with the
//! outgoing source kept on program at full level meanwhile. A playlist whose
//! scene comes on program starts a new song, and its first live pair comes
//! ~10 boundaries after the cut (box run 1, #215 comment 5855833871); a fade
//! laid over that wait mixed the outgoing song against silence. The wait is
//! bounded by [`CUE_WAIT_MAX_SLOTS`]; then the fade starts anyway. A Cut
//! never waits.
//!
//! The window's stamps use exact grid indices
//! (`sp_core::genlock::{grid_index_100ns, grid_boundary_100ns}`): at 30 fps
//! the slots are 333 333 or 333 334 × 100 ns wide, so `start + k · interval`
//! would drift off the grid.
//!
//! This file also holds the transition SPEC, meaning what the next cut does:
//! the operator's `program_transition` setting, else the default fade
//! ([`effective_spec`]), plus the telemetry types. The window bookkeeping
//! lives in `program_bus.rs`, the audio crossfade's call in `program_audio.rs`, and the
//! task that keeps the spec in step with the settings in
//! `program_transition_settings.rs` (#221 L5 deleted the OBS follow, and
//! with it cg OBS's transition as a source of the spec).

use std::f64::consts::FRAC_PI_2;

use serde::Serialize;
use sp_core::genlock::{GENLOCK_GRID_FPS, grid_boundary_100ns, grid_index_100ns};
use sp_ndi::AudioFrame;

use crate::playback::submit_handoff::SubmitJob;

/// The longest window a transition may take: 300 slots (10 s at 30 fps). A
/// longer configured duration is clamped to it.
pub const MAX_TRANSITION_SLOTS: u32 = 300;

// The Q8 weight of the `to` picture: 0 = all `from`, 256 = all `to`. #223
// S1a: one unit with the `SP-program-MAX` compositor (`sp_core::blend`).
pub use sp_core::blend::Q8_ONE;

/// The cue gate's bound (`CUE_WAIT_MAX` = 500 ms): a fade waits at most this
/// many boundaries (15 at 30 fps) for the incoming source's first live pair,
/// then starts anyway ([`Cue::Waiting`]).
pub const CUE_WAIT_MAX_SLOTS: u32 = 15;

/// What a cut does on `SP-program`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TransitionKind {
    /// A hard switch on one boundary (the #209 cut).
    Cut,
    /// A crossfade over `n_slots` boundaries.
    Fade,
}

/// Where the transition in force comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SpecSource {
    /// The operator's choice (`program_transition = fade | cut`).
    Setting,
    /// None chosen (no `program_transition`, or a value that is neither, the
    /// retired `obs` included): the default Fade of `program_transition_ms`.
    /// Also the bus's starting Cut, before the settings were read.
    Fallback,
}

/// The transition the next cut uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TransitionSpec {
    pub kind: TransitionKind,
    /// The configured duration (0 for a Cut).
    pub duration_ms: u32,
    /// The window length in grid slots (0 for a Cut).
    pub n_slots: u32,
    pub source: SpecSource,
}

impl TransitionSpec {
    /// A hard cut.
    pub fn cut(source: SpecSource) -> Self {
        Self {
            kind: TransitionKind::Cut,
            duration_ms: 0,
            n_slots: 0,
            source,
        }
    }

    /// A crossfade of `duration_ms`, rounded to whole slots ([`slots_for_ms`]).
    pub fn fade(duration_ms: u32, source: SpecSource) -> Self {
        Self {
            kind: TransitionKind::Fade,
            duration_ms,
            n_slots: slots_for_ms(duration_ms),
            source,
        }
    }
}

/// A duration in whole grid slots: rounded to the nearest slot, at least 1,
/// at most [`MAX_TRANSITION_SLOTS`] (300 ms → 9 slots at 30 fps).
pub fn slots_for_ms(duration_ms: u32) -> u32 {
    let slots = (u64::from(duration_ms) * GENLOCK_GRID_FPS as u64 + 500) / 1000;
    slots.clamp(1, u64::from(MAX_TRANSITION_SLOTS)) as u32
}

/// The operator's `program_transition` setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionMode {
    /// Always a Fade of `program_transition_ms`.
    Fade,
    /// Always a hard Cut.
    Cut,
}

impl TransitionMode {
    /// The stored words, the default first.
    pub const NAMES: [&'static str; 2] = ["fade", "cut"];

    /// The stored word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fade => "fade",
            Self::Cut => "cut",
        }
    }

    /// `fade` / `cut` (trimmed); anything else, or no value, is none (the
    /// default fade). #221 L5: the retired `obs` (follow cg OBS's scene
    /// transition) is no choice any more and reads as none too.
    pub fn parse(raw: Option<&str>) -> Option<Self> {
        match raw.map(str::trim) {
            Some("fade") => Some(Self::Fade),
            Some("cut") => Some(Self::Cut),
            _ => None,
        }
    }
}

/// The spec every cut (the dashboard, the #213 remote control) uses: the
/// operator's `mode`, else (none chosen) a Fade of `ms`, the default.
pub fn effective_spec(mode: Option<TransitionMode>, ms: u32) -> TransitionSpec {
    match mode {
        Some(TransitionMode::Cut) => TransitionSpec::cut(SpecSource::Setting),
        Some(TransitionMode::Fade) => TransitionSpec::fade(ms, SpecSource::Setting),
        None => TransitionSpec::fade(ms, SpecSource::Fallback),
    }
}

/// Where a window stands with its cue (#215 cue gate, see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    /// The mix runs from the window's `start_100ns` (a Cut, or the cue opened).
    Open,
    /// The fade waits for the incoming source's first live pair; the outgoing
    /// source stays on program at full level meanwhile. It opens on
    /// `deadline_100ns` at the latest.
    Waiting { deadline_100ns: i64 },
    /// A later cut landed inside its span (on or before its end,
    /// [`Window::holds_on_air`]) while it was still waiting: it never opens,
    /// and its outgoing source stays on program at full level to its end.
    Frozen,
}

/// One transition window on the program grid (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    /// The outgoing source; `None` = nothing was on program (a fade up from
    /// the standby).
    pub from: Option<i64>,
    pub to: i64,
    pub kind: TransitionKind,
    /// The cut boundary: `to` owns every boundary from here on, and the
    /// window takes `from`'s pairs from here to `end_100ns`.
    pub cut_100ns: i64,
    /// The first MIXED boundary: the cut boundary, or the boundary the cue
    /// opened on (the cut boundary while the window still waits).
    pub start_100ns: i64,
    /// The window length the mix curve is laid over.
    pub n_slots: u32,
    /// The first boundary after the window: exclusive, and moved earlier when
    /// a later cut starts inside the window ([`Window::truncate`]). While the
    /// cue waits, the latest end the window can still reach.
    pub end_100ns: i64,
    pub cue: Cue,
    start_index: i64,
}

impl Window {
    /// An OPEN window of a cut from `from` to `to` on `start` with `spec`: its
    /// mix runs from `start` (a Cut: zero boundaries).
    pub fn new(from: Option<i64>, to: i64, start_100ns: i64, spec: &TransitionSpec) -> Self {
        let start_index = grid_index_100ns(start_100ns, GENLOCK_GRID_FPS);
        Self {
            from,
            to,
            kind: spec.kind,
            cut_100ns: start_100ns,
            start_100ns,
            n_slots: spec.n_slots,
            end_100ns: grid_boundary_100ns(start_index + i64::from(spec.n_slots), GENLOCK_GRID_FPS),
            cue: Cue::Open,
            start_index,
        }
    }

    /// The window a cut on `cut` opens (#215 cue gate): a Cut is open at once
    /// (zero boundaries); a Fade waits for the incoming source's first live
    /// pair, at most [`CUE_WAIT_MAX_SLOTS`] boundaries, so until its cue opens
    /// it may end as late as the cut + that wait + `n_slots`. A fade INTO
    /// Blank (#245) opens at once: its black is the standby, always ready.
    pub fn cued(from: Option<i64>, to: i64, cut_100ns: i64, spec: &TransitionSpec) -> Self {
        let mut window = Self::new(from, to, cut_100ns, spec);
        if spec.n_slots > 0 && to != sp_core::config::PROGRAM_BLANK_ID {
            let cut_index = window.start_index;
            let at =
                |slots: u32| grid_boundary_100ns(cut_index + i64::from(slots), GENLOCK_GRID_FPS);
            window.cue = Cue::Waiting {
                deadline_100ns: at(CUE_WAIT_MAX_SLOTS),
            };
            window.end_100ns = at(CUE_WAIT_MAX_SLOTS + spec.n_slots);
        }
        window
    }

    /// Whether the window takes `from`'s pair for boundary `b` (from the cut
    /// boundary to the end, the cue's wait included).
    pub fn covers(&self, boundary_100ns: i64) -> bool {
        boundary_100ns >= self.cut_100ns && boundary_100ns < self.end_100ns
    }

    /// The slot `k` of boundary `b` in the mix, `None` outside it (and while
    /// the cue does not run the mix).
    pub fn slot(&self, boundary_100ns: i64) -> Option<u32> {
        if self.cue != Cue::Open
            || boundary_100ns < self.start_100ns
            || boundary_100ns >= self.end_100ns
        {
            return None;
        }
        u32::try_from(grid_index_100ns(boundary_100ns, GENLOCK_GRID_FPS) - self.start_index).ok()
    }

    /// The cue opened on boundary `at`: the mix runs from there over
    /// `n_slots`, never past an end a later cut set. Returns how many
    /// boundaries the window waited (0 = live on the cut boundary).
    pub fn open(&mut self, at_100ns: i64) -> u32 {
        let at_index = grid_index_100ns(at_100ns, GENLOCK_GRID_FPS);
        let waited = at_index - grid_index_100ns(self.cut_100ns, GENLOCK_GRID_FPS);
        self.start_100ns = at_100ns;
        self.start_index = at_index;
        let mix_end = grid_boundary_100ns(at_index + i64::from(self.n_slots), GENLOCK_GRID_FPS);
        self.end_100ns = self.end_100ns.min(mix_end);
        self.cue = Cue::Open;
        u32::try_from(waited).unwrap_or(0)
    }

    /// Whether the window holds its OUTGOING source on program at full level
    /// just before a cut on `boundary`: its cue waits or was frozen, and its
    /// span reaches `boundary` — cut on or before it, end on or after it (a
    /// frozen window's end may lie on or after a later cut: cut boundaries
    /// are not monotone). The ONE rule for both `ProgramCore::on_air` and
    /// [`Window::truncate`]'s freeze, so they never disagree.
    pub fn holds_on_air(&self, boundary_100ns: i64) -> bool {
        self.cue != Cue::Open
            && self.cut_100ns <= boundary_100ns
            && boundary_100ns <= self.end_100ns
    }

    /// End the window at `at` (a later cut starts there). A cue still
    /// waiting whose span reaches `at` is FROZEN — it never opens, and the
    /// new window fades out of its outgoing source; one whose latest end is
    /// before `at` is left to open, its fade is over before the new cut.
    /// Returns whether it froze the cue.
    pub fn truncate(&mut self, at_100ns: i64) -> bool {
        let freezes = matches!(self.cue, Cue::Waiting { .. }) && self.holds_on_air(at_100ns);
        if freezes {
            self.cue = Cue::Frozen;
        }
        self.end_100ns = self.end_100ns.min(at_100ns);
        freezes
    }

    /// How many boundaries the mix covers: `n_slots`, or fewer once a later
    /// cut truncated it; `n_slots` while the cue waits, 0 once frozen.
    pub fn covered(&self) -> u32 {
        match self.cue {
            Cue::Open => {
                u32::try_from(grid_index_100ns(self.end_100ns, GENLOCK_GRID_FPS) - self.start_index)
                    .unwrap_or(0)
            }
            Cue::Waiting { .. } => self.n_slots,
            Cue::Frozen => 0,
        }
    }

    /// How many of the mix's boundaries are at or before `last` (the last
    /// boundary the program committed); 0 while the cue does not run the mix.
    pub fn served(&self, last: Option<i64>) -> u32 {
        if self.cue != Cue::Open {
            return 0;
        }
        let upto = last.map_or(0, |l| {
            grid_index_100ns(l, GENLOCK_GRID_FPS) - self.start_index + 1
        });
        u32::try_from(upto.clamp(0, i64::from(self.covered()))).unwrap_or(0)
    }
}

/// The Q8 weight of the `to` picture on slot `k` of an `n`-slot window: the
/// midpoint fraction (k + ½)/n, rounded (`k = 4` of `n = 9` → 128 = ½).
pub fn weight_q8(slot: u32, n_slots: u32) -> u32 {
    let n = u64::from(n_slots.max(1));
    let w = (u64::from(Q8_ONE) * (2 * u64::from(slot) + 1) + n) / (2 * n);
    w.min(u64::from(Q8_ONE)) as u32
}

/// The equal-power gains `(cos θ, sin θ)` of sample `j` of a `total`-sample
/// window, θ = π/2 · (j + ½)/total. θ steps by exactly π/(2·total) per sample,
/// across boundary edges too.
pub fn crossfade_gains(sample: u64, total: u64) -> (f32, f32) {
    let theta = FRAC_PI_2 * (sample as f64 + 0.5) / total.max(1) as f64;
    (theta.cos() as f32, theta.sin() as f32)
}

/// Sample `channel` of frame `frame` of a side's block: a mono block feeds
/// every channel, and a missing side, sample or channel is silence.
fn side_sample(side: Option<&AudioFrame>, frame: usize, channel: usize) -> f32 {
    let Some(block) = side else {
        return 0.0;
    };
    let channels = block.channels as usize;
    if channels == 0 {
        return 0.0;
    }
    block
        .data
        .get(frame * channels + channel.min(channels - 1))
        .copied()
        .unwrap_or(0.0)
}

/// The program's audio format for one mixed block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioFormat {
    /// Frames per boundary (1600 at 48 kHz / 30 fps).
    pub frames: usize,
    pub channels: u32,
    pub sample_rate: u32,
}

/// Crossfade one boundary's blocks: frame `i` is sample `first + i` of a
/// `total`-sample window.
pub fn mix_audio_block(
    from: Option<&AudioFrame>,
    to: Option<&AudioFrame>,
    first: u64,
    total: u64,
    format: AudioFormat,
) -> AudioFrame {
    let channels = format.channels as usize;
    // Collected, not pre-sized: a capacity formula would be an equivalent
    // mutant (only the allocation changes).
    let data = (0..format.frames)
        .flat_map(|i| {
            let (g_from, g_to) = crossfade_gains(first + i as u64, total);
            (0..channels)
                .map(move |c| g_from * side_sample(from, i, c) + g_to * side_sample(to, i, c))
        })
        .collect();
    AudioFrame {
        data,
        channels: format.channels,
        sample_rate: format.sample_rate,
        timecode_100ns: None,
    }
}

/// One boundary inside a transition window, for the `SP-program` sender: both
/// sources' pairs (`None` = that side is the standby).
pub struct MixJob {
    pub stamp_100ns: i64,
    pub from: Option<SubmitJob>,
    pub to: Option<SubmitJob>,
    /// The boundary's slot `k` in the window.
    pub slot: u32,
    pub n_slots: u32,
}

impl MixJob {
    /// The `to` picture's Q8 weight on this boundary.
    pub fn weight_q8(&self) -> u32 {
        weight_q8(self.slot, self.n_slots)
    }

    /// The window sample index of this boundary's first frame, and the
    /// window's total samples, for `frames` frames per boundary.
    pub fn sample_span(&self, frames: usize) -> (u64, u64) {
        let frames = frames as u64;
        (
            u64::from(self.slot) * frames,
            u64::from(self.n_slots) * frames,
        )
    }
}

/// Transition counters (`GET /api/v1/program` → `transition`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TransitionCounters {
    /// Windows the program served to their end (cuts included).
    pub transitions_done: u64,
    /// Boundaries emitted as one mixed pair.
    pub mixed_boundaries: u64,
    /// Mixed boundaries on which a source's side was missing (mixed against
    /// the standby).
    pub side_fills: u64,
    /// #215 cue gate: how many boundaries the LAST fade waited for the
    /// incoming source's first live pair (0 = live on the cut boundary,
    /// [`CUE_WAIT_MAX_SLOTS`] = it timed out).
    pub cue_wait_boundaries: u64,
    /// Fades that started without a live incoming pair once the cue gate's
    /// wait ran out.
    pub cue_timeouts: u64,
}

/// The running or next transition window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ActiveWindow {
    pub from: Option<i64>,
    pub to: i64,
    pub start_boundary_100ns: i64,
    pub n_slots: u32,
    /// Window boundaries the program already emitted.
    pub served_slots: u32,
    /// `served_slots` in percent of the boundaries the window covers
    /// (`n_slots`, or fewer once a later cut truncated it).
    pub progress: u32,
}

impl ActiveWindow {
    /// `w` as served up to `last`.
    pub fn of(w: &Window, last: Option<i64>) -> Self {
        let served = w.served(last);
        Self {
            from: w.from,
            to: w.to,
            start_boundary_100ns: w.start_100ns,
            n_slots: w.n_slots,
            served_slots: served,
            progress: served * 100 / w.covered().max(1),
        }
    }
}

/// `GET /api/v1/program` → `transition`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TransitionStatus {
    /// The spec the next cut uses.
    pub kind: TransitionKind,
    pub duration_ms: u32,
    pub n_slots: u32,
    pub source: SpecSource,
    /// The running (or pending) fade window, `None` when none.
    pub active: Option<ActiveWindow>,
    #[serde(flatten)]
    pub counters: TransitionCounters,
}

#[cfg(test)]
#[path = "program_transition_tests.rs"]
mod tests;
