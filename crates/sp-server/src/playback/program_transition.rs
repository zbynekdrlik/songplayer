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
//! - **video**: a per-pixel linear blend of the two NV12 frames at the
//!   boundary's midpoint fraction α = (k + ½)/n, in integer Q8 math
//!   ([`weight_q8`]). #223: the blend is drawn in the `SP-program` canvas
//!   (FHD, `program_canvas.rs`). A picture that is not a canvas picture is
//!   FITTED into it ([`FitPlan`]: bilinear, aspect kept, centred,
//!   studio-black bars), so the picture dissolves whatever the catalog's
//!   resolutions (#215 addendum A). Both sides' fits and the blend are ONE
//!   pass, split into row bands on the sender's persistent band workers
//!   ([`mix_nv12_into`], the child module `nv12_mix.rs`, #215 addendum 3 and
//!   the #223 follow-up, `band_pool.rs`); the two-pass form (each side
//!   `FitPlan::apply`'d, then `blend_nv12_into`) is kept as the test-only
//!   reference it is pinned against;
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
//! lives in `program_bus.rs`, the mixing call in `program_output.rs`, and the
//! task that keeps the spec in step with the settings in
//! `program_transition_settings.rs` (#221 L5 deleted the OBS follow, and
//! with it cg OBS's transition as a source of the spec).

use std::f64::consts::FRAC_PI_2;

use serde::Serialize;
use sp_core::genlock::{GENLOCK_GRID_FPS, grid_boundary_100ns, grid_index_100ns};
use sp_core::nv12::{nv12_chroma_row, nv12_len};
use sp_ndi::AudioFrame;

use crate::playback::nv12_fit::{Fill, Place, aspect_fit};
use crate::playback::submit_handoff::SubmitJob;

// #215 addendum 3 + #223: the fused, row-banded fit of both sides + blend —
// a child module, so it reads `FitPlan`'s private rectangle and taps
// (1000-line cap).
#[path = "nv12_mix.rs"]
mod nv12_mix;
pub use nv12_mix::{
    MAX_MIX_BANDS, MIX_THREAD_NAME, Paint, Side, cover_of, mix_bands, mix_nv12_into,
};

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

/// Half a pixel in Q8: a fitted picture samples its source at the destination
/// pixel CENTRES ([`FitPlan`]).
const HALF_PIXEL_Q8: u64 = 128;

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

/// Blend two NV12 frames of the SAME layout into `out` (appended): per byte
/// `(f·(256 − w) + t·w + 128) >> 8`. Y and the interleaved UV plane blend
/// alike, since both are linear in the same weight. Test-only since #215
/// addendum 3: the reference [`mix_nv12_into`] is pinned against (the sender
/// blends in its one fused pass).
#[cfg(test)]
pub fn blend_nv12_into(from: &[u8], to: &[u8], weight: u32, out: &mut Vec<u8>) {
    let weight = weight.min(Q8_ONE);
    let keep = Q8_ONE - weight;
    out.extend(
        from.iter()
            .zip(to)
            .map(|(&f, &t)| ((u32::from(f) * keep + u32::from(t) * weight + 128) >> 8) as u8),
    );
}

/// A picture's memory layout; two pictures blend byte for byte only when these
/// are equal. Since #223 a fade is drawn in the 1920×1080 `SP-program` canvas:
/// every side that is not a canvas picture is fitted into the canvas as it is
/// read ([`FitPlan`], `program_canvas.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub len: usize,
}

impl Layout {
    /// The layout of a source's boundary picture.
    pub fn of(job: &SubmitJob) -> Self {
        Self {
            width: job.width,
            height: job.height,
            stride: job.stride,
            len: job.video.len(),
        }
    }
}

/// The NV12 studio black of `layout`, appended to `out`: Y 16 over the
/// `stride × height` luma plane, then 128 (neutral chroma) for the rest of the
/// buffer: the canvas a [`FitPlan`] draws the fitted picture on (the bars).
/// Test-only since #223: `FitPlan::apply`'s canvas, and a missing side, in
/// the two-pass reference. The kernel draws the same bytes as
/// [`Side::Black`] without a buffer (a fade's missing side, the
/// `SP-program` canvas black).
#[cfg(test)]
pub fn black_nv12_into(layout: Layout, out: &mut Vec<u8>) {
    let luma = (layout.stride as usize * layout.height as usize).min(layout.len);
    out.extend(std::iter::repeat_n(16u8, luma));
    out.extend(std::iter::repeat_n(128u8, layout.len - luma));
}

/// One bilinear tap along an axis: the two neighbouring source pixels and the
/// Q8 weight of the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tap {
    i0: usize,
    i1: usize,
    w: u32,
}

/// The tap of destination pixel `d` of a `fitted`-pixel run that shows a
/// `src`-pixel source run: the pixel CENTRES line up, so the source position
/// is `(d + ½) · src / fitted − ½` (in Q8, floored), clamped to the source's
/// first and last pixel.
fn tap(d: u32, fitted: u32, src: u32) -> Tap {
    let q = ((2 * u64::from(d) + 1) * u64::from(src) * HALF_PIXEL_Q8 / u64::from(fitted.max(1)))
        .saturating_sub(HALF_PIXEL_Q8);
    let i0 = (q >> 8) as usize;
    let last = src.saturating_sub(1) as usize;
    if i0 >= last {
        return Tap {
            i0: last,
            i1: last,
            w: 0,
        };
    }
    Tap {
        i0,
        i1: i0 + 1,
        w: (q & 0xff) as u32,
    }
}

/// One bilinear sample in Q8: each row `a·(256 − wx) + b·wx`, then the two
/// rows `top·(256 − wy) + bottom·wy`, rounded.
fn bilinear(p00: u8, p01: u8, p10: u8, p11: u8, wx: u32, wy: u32) -> u8 {
    let top = u32::from(p00) * (Q8_ONE - wx) + u32::from(p01) * wx;
    let bottom = u32::from(p10) * (Q8_ONE - wx) + u32::from(p11) * wx;
    ((top * (Q8_ONE - wy) + bottom * wy + (1 << 15)) >> 16) as u8
}

/// Whether `layout` is an NV12 picture a buffer of `len` bytes holds whole:
/// a stride that fits a row of chroma pairs, and a luma plane + a half-height
/// chroma plane of `stride` bytes per row. (A zero-size picture passes, and
/// draws nothing: its placement, or its capped destination, is empty.) The
/// two sizes are `sp_core::nv12`'s, which the `SP-program-MAX` compositor
/// checks its pictures by too (#223 S1a).
fn nv12_whole(layout: Layout, len: usize) -> bool {
    let stride = layout.stride as usize;
    stride >= nv12_chroma_row(layout.width) && len >= nv12_len(layout.stride, layout.height)
}

/// How a picture is fitted into another layout (#215 addendum A; since #223
/// always the `SP-program` canvas, `program_canvas.rs`): its aspect kept,
/// scaled until it fills one axis, centred, with studio-black bars (Y 16,
/// UV 128) on the other. Bilinear in Q8 fixed point, the luma plane and the
/// half-resolution chroma plane each on their own grid. The rectangle is
/// even in every coordinate (unless the destination is under 2×2), so each
/// chroma sample covers exactly its 2×2 luma block. Built ONCE per pair of
/// layouts (the column taps are precomputed, the row taps are one per row)
/// and drawn by [`mix_nv12_into`] as one [`Side::Fitted`] of a picture: alone
/// for a plain fit, or blended with the fade's other side as it is fitted
/// (#215 addendum 3; both sides in the one pass since the #223 follow-up).
///
/// #392 gap 3: a presentation item's picture is placed by its mode
/// ([`FitPlan::placed`]): whole as above (`Fit`, and a song's
/// `Target`: the canvas's own rule), or covering the destination with the
/// overflow cut off (`Fill`: the taps sample the picture's middle part,
/// columns as well as rows), or stretched over it (`Stretch`). The fitted
/// rectangle is then the whole destination: no bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FitPlan {
    src: Layout,
    dst: Layout,
    /// #392 gap 3: the mode it places by.
    place: Place,
    /// The fitted picture's rectangle in the destination, in luma pixels.
    x0: usize,
    y0: usize,
    width: u32,
    height: u32,
    /// #392 gap 3: the rows of the picture scaled to `scaled` rows (the
    /// rectangle's own height unless a cover cuts rows off) that the
    /// rectangle shows from `crop` on.
    rows: Crop,
    /// Per column of the rectangle: the luma tap.
    luma: Vec<Tap>,
    /// Per column of the rectangle's chroma (half its width): the chroma tap.
    chroma: Vec<Tap>,
}

/// #392 gap 3: which part of a picture scaled to `scaled` pixels along an
/// axis a run of the fitted rectangle shows: from pixel `crop` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Crop {
    crop: u32,
    scaled: u32,
}

impl Crop {
    /// Along an axis of `fill` whose placement covers `placed` pixels, of
    /// which the destination keeps `kept` (under a 2×2 destination, its
    /// size): the scaled size less what the cap took (the whole picture's
    /// taps are then exactly the capped rectangle's, as before).
    fn of(crop: u32, scaled: u32, placed: u32, kept: u32) -> Self {
        Self {
            crop,
            scaled: scaled - (placed - kept),
        }
    }

    /// The tap of pixel `d` of the rectangle's run along this axis of a
    /// `src`-pixel source run; `halve` = on the half-size chroma grid (the
    /// crop and the scaled size halved, both even).
    fn tap(self, d: u32, src: u32, halve: bool) -> Tap {
        let (crop, scaled) = if halve {
            (self.crop / 2, self.scaled / 2)
        } else {
            (self.crop, self.scaled)
        };
        tap(crop + d, scaled, src)
    }
}

impl FitPlan {
    /// The plan that fits a `src` picture into `dst`: placed like the preview
    /// letterbox places it (`nv12_fit::aspect_fit`), capped at a destination
    /// too small for its 2×2 minimum. A song's picture: [`FitPlan::placed`]
    /// by [`Place::Target`].
    pub fn new(src: Layout, dst: Layout) -> Self {
        Self::placed(src, dst, Place::Target)
    }

    /// #392 gap 3: the plan that places a `src` picture into `dst` by
    /// `place` (`sp_core::fit::Place::fill`; [`Place::Target`] = the
    /// canvas's own rule, `aspect_fit`), capped at a destination too small
    /// for its 2×2 minimum.
    pub fn placed(src: Layout, dst: Layout, place: Place) -> Self {
        let rule = |fill: Option<Fill>| {
            fill.unwrap_or_else(|| {
                Fill::whole(aspect_fit(src.width, src.height, dst.width, dst.height))
            })
        };
        let fill = rule(place.fill(src.width, src.height, dst.width, dst.height));
        let at = fill.place;
        let (width, height) = (at.w.min(dst.width), at.h.min(dst.height));
        let cols = Crop::of(fill.crop_left, fill.scaled_w, at.w, width);
        let luma = (0..width).map(|x| cols.tap(x, src.width, false)).collect();
        let chroma = (0..width / 2)
            .map(|x| cols.tap(x, src.width.div_ceil(2), true))
            .collect();
        Self {
            src,
            dst,
            place,
            x0: at.off_x as usize,
            y0: at.off_y as usize,
            width,
            height,
            rows: Crop::of(fill.crop_top, fill.scaled_h, at.h, height),
            luma,
            chroma,
        }
    }

    /// Whether this plan places a `src` picture into `dst` by `place` (#223:
    /// the canvas keeps the plans used last, `program_canvas.rs`, and builds
    /// one for another layout; #392 gap 3: or another mode).
    pub fn fits(&self, src: Layout, dst: Layout, place: Place) -> bool {
        self.src == src && self.dst == dst && self.place == place
    }

    /// The luma tap of the rectangle's row `y`.
    fn luma_row(&self, y: u32) -> Tap {
        self.rows.tap(y, self.src.height, false)
    }

    /// The chroma tap of the rectangle's chroma row `y`.
    fn chroma_row(&self, y: u32) -> Tap {
        self.rows.tap(y, self.src.height.div_ceil(2), true)
    }

    /// The fitted rectangle `(x0, y0, width, height)` in destination pixels.
    pub fn rect(&self) -> (usize, usize, u32, u32) {
        (self.x0, self.y0, self.width, self.height)
    }

    /// Fit `src` (the plan's source layout) into the destination layout,
    /// appended to `out`: exactly `dst.len` bytes, the bars studio black. A
    /// source (or destination) buffer that is not a whole NV12 picture of its
    /// layout gives the black canvas alone, never a panic. Test-only since
    /// #215 addendum 3: with `blend_nv12_into`, the two-pass reference the
    /// fused [`mix_nv12_into`] is pinned against, byte for byte.
    #[cfg(test)]
    pub fn apply(&self, src: &[u8], out: &mut Vec<u8>) {
        let base = out.len();
        black_nv12_into(self.dst, out);
        if !nv12_whole(self.src, src.len()) || !nv12_whole(self.dst, self.dst.len) {
            return;
        }
        let out = &mut out[base..];
        let (ss, ds) = (self.src.stride as usize, self.dst.stride as usize);
        let (sh, dh) = (self.src.height as usize, self.dst.height as usize);
        let width = self.width as usize;
        for y in 0..self.height {
            let row = self.luma_row(y);
            let (r0, r1) = (&src[row.i0 * ss..], &src[row.i1 * ss..]);
            let at = (self.y0 + y as usize) * ds + self.x0;
            for (o, c) in out[at..at + width].iter_mut().zip(&self.luma) {
                *o = bilinear(r0[c.i0], r0[c.i1], r1[c.i0], r1[c.i1], c.w, row.w);
            }
        }
        // The interleaved UV plane: half the rows, pairs of bytes per column.
        let (s_uv, d_uv) = (ss * sh, ds * dh);
        for y in 0..self.height / 2 {
            let row = self.chroma_row(y);
            let (r0, r1) = (&src[s_uv + row.i0 * ss..], &src[s_uv + row.i1 * ss..]);
            let at = d_uv + (self.y0 / 2 + y as usize) * ds + self.x0;
            for (uv, c) in out[at..at + width]
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip(&self.chroma)
            {
                for (k, o) in uv.iter_mut().enumerate() {
                    let (a, b) = (2 * c.i0 + k, 2 * c.i1 + k);
                    *o = bilinear(r0[a], r0[b], r1[a], r1[b], c.w, row.w);
                }
            }
        }
    }
}

/// Fit the NV12 picture `src` of `src_layout` into `dst_layout` (appended to
/// `out`, [`FitPlan::apply`]), building the plan every call. Test-only (#215
/// addendum 3): the sender keeps its plans (`program_canvas.rs`) and draws
/// them with [`mix_nv12_into`].
#[cfg(test)]
pub fn fit_nv12_into(src: &[u8], src_layout: Layout, dst_layout: Layout, out: &mut Vec<u8>) {
    FitPlan::new(src_layout, dst_layout).apply(src, out);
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
