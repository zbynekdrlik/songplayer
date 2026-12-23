//! #360: the share's sound on the program clock — one 48 kHz program block
//! per boundary out of the notebook's PCM, with no skip and no insert in
//! normal operation (design 7487172530, ROZHODNUTÉ 7562879215 §3).
//!
//! - **Resampler:** ONE rubato `Async` sinc stage, dstack's drifting
//!   converter (`Converter::drifting`, the ASIO output's), from the
//!   session's rate to 48 kHz with a FIXED OUTPUT of one block: each
//!   boundary asks it for exactly 1600 frames and it says how many input
//!   frames that takes.
//! - **Servo:** dstack's `Controller` (`Basis::Arrival`) holds the playout
//!   buffer's depth at the target; its correction is the converter's ppm
//!   (more output per input when too little is buffered). The notebook is the
//!   PRODUCER, so its rate point is mirrored (`other = now + lag`, the lag
//!   `now − produced` smoothed by [`LagFilter`]): a notebook running fast
//!   reads as a negative rate. A delivery stall is left out of the lag: a
//!   lag more than [`STALL_GATE_S`] over the arrival envelope (its least
//!   value over the last one or two 5 s windows, [`ArrivalClock`]) holds the
//!   mean (#360: a stall's slow return through the mean read as drift,
//!   −1500 ppm for a notebook at −69, and held the converter at its limit
//!   until the buffer ran out), and a lasting step of the lag moves the mean
//!   as a level. The held mean also hides a stall from dstack's own stall
//!   check (a window whose rate point moves over 100 000 ppm): that one
//!   still sees a level step, which flushes the fit (it locks again a
//!   minute later), never a slope.
//! - **Underrun:** the block that would need more than is buffered is not
//!   made: the block held back (a one-block delay line, 33.3 ms) fades out
//!   over [`FADE_FRAMES`], silence follows until the buffer is back at its
//!   target, the first block fades in. One underrun counted per gap. The
//!   target grows to cover the whole stall (the depth that ran out + how
//!   long nothing came) with [`STALL_HEADROOM`] (at most up to
//!   [`MAX_TARGET_S`]); after [`SHRINK_AFTER_S`] clean it shrinks by
//!   [`SHRINK_STEP_S`] every [`SHRINK_EVERY_S`] down to [`BASE_TARGET_S`].
//!   The controller always holds [`BASE_TARGET_S`]: the depth it sees is
//!   offset by the target's growth, so a shrink is drained by the ratio, never
//!   a skip.
//! - **Last resort:** a depth more than [`HARD_EXCESS_S`] over the target (a
//!   burst after a long stall) is skipped down to the target under a fade
//!   (`skips`, a fault). Under it nothing is done: what is buffered plays.
//!
//! Pure apart from the converter (real code, run in the tests): the share
//! input thread calls [`AudioStage::step`] once per boundary.

use dstack_resample::asrc::{Basis, Controller, Step};
use dstack_resample::{Converter, Fixed};
use sp_core::audio_outputs::PROGRAM_RATE;
use sp_core::screen_share::{STATE_BUFFERING, STATE_IDLE, STATE_PLAYING, STATE_REFILLING};

use super::playout::Playout;
use super::video::ArrivalClock;
use crate::playback::vban_packet::{VBAN_BLOCK_FRAMES, VBAN_BLOCK_SAMPLES, VBAN_CHANNELS};

/// The depth held, s (the design's 400 ms).
pub const BASE_TARGET_S: f64 = 0.4;
/// The most the target grows to, s.
pub const MAX_TARGET_S: f64 = 1.5;
/// The headroom over a stall the target grows to: half of it again.
pub const STALL_HEADROOM: f64 = 1.5;

/// #360: how the sharer's socket reached SongPlayer. The public path (the
/// Cloudflare tunnel) stalls for up to a second (live 14.12.2026: about
/// 0.6 and 0.9 s in a minute, three gaps at the LAN's 400 ms), so a share
/// that came that way starts and stays at the deepest target: the picture
/// is placed against the sound leaving, so the depth adds latency only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SharePath {
    /// The hall's LAN (or any direct connection).
    #[default]
    Lan,
    /// Through the Cloudflare tunnel (the request carried `cf-ray`).
    Tunnel,
}

impl SharePath {
    /// The target a session on this path starts at and never shrinks under, s.
    pub fn start_target_s(self) -> f64 {
        match self {
            SharePath::Lan => BASE_TARGET_S,
            SharePath::Tunnel => MAX_TARGET_S,
        }
    }
}
/// Clean time before the target shrinks, s (10 min).
pub const SHRINK_AFTER_S: f64 = 600.0;
/// One shrink, s.
pub const SHRINK_STEP_S: f64 = 0.05;
/// Time between shrinks, s.
pub const SHRINK_EVERY_S: f64 = 60.0;
/// A depth this far off the target is the last resort, s.
pub const HARD_EXCESS_S: f64 = 1.0;
/// The calm zone, ms: a window-mean offset inside it is left to the level
/// loop. The depth is read per boundary while 10 ms chunks arrive in network
/// bursts, so its window mean moves by tens of ms with no clock behind it
/// (the ASIO output's 1 ms would brake on that noise).
pub const CALM_ZONE_MS: f64 = 25.0;
/// The controller's floor, s: never reached. The depth it sees is offset by
/// the target's growth, so it reads below 0 while a grown target drains;
/// the stage itself finds an underrun (a block it cannot make).
pub const DEPTH_FLOOR_S: f64 = -10.0;
/// A fade, frames at 48 kHz (5 ms).
pub const FADE_FRAMES: usize = 240;

/// Where the stage is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StageState {
    /// No session with sound.
    Idle,
    /// Filling to the target before the first block.
    Buffering,
    Playing,
    /// After an underrun: `since_s` it began, `resumed` once frames came
    /// again (the stall's end, which sizes the target's growth).
    Refilling {
        since_s: f64,
        resumed: bool,
    },
}

impl StageState {
    /// The status word (`sp_core::screen_share`).
    pub fn as_str(self) -> &'static str {
        match self {
            StageState::Idle => STATE_IDLE,
            StageState::Buffering => STATE_BUFFERING,
            StageState::Playing => STATE_PLAYING,
            StageState::Refilling { .. } => STATE_REFILLING,
        }
    }
}

/// The stage's figures for the status.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StageStatus {
    pub target_ms: f64,
    pub ppm: f64,
    pub rate_ppm: f64,
    pub locked: bool,
    pub underruns: u64,
    pub skips: u64,
}

/// One boundary's sound: the block and the capture stamp of its first frame
/// (`None`: silence, or a block whose stamp is unknown).
#[derive(Debug)]
pub struct StageOut<'a> {
    pub samples: &'a [f32],
    pub ts_us: Option<i64>,
}

/// See the module doc.
pub struct AudioStage {
    conv: Option<Converter>,
    controller: Controller,
    state: StageState,
    target_s: f64,
    /// The session's start target, the floor a grown target shrinks back to
    /// ([`SharePath::start_target_s`]).
    floor_target_s: f64,
    /// The most it grows to: [`MAX_TARGET_S`], less for a web page.
    most_target_s: f64,
    last_underrun_s: f64,
    last_shrink_s: f64,
    underruns: u64,
    skips: u64,
    /// The buffer this stage was started for ([`Playout::epoch`]).
    epoch: u64,
    /// The block held back one boundary (the delay line) and its stamp.
    held: Vec<f32>,
    held_audio: bool,
    held_ts_us: Option<i64>,
    fade_in_next: bool,
    /// The lag's least value (the stall gate's floor), noted while playing.
    envelope: ArrivalClock,
    lag: LagFilter,
    out: Vec<f32>,
    taken: Vec<f32>,
    input: Vec<f64>,
    output: Vec<f64>,
}

impl Default for AudioStage {
    fn default() -> Self {
        Self::new()
    }
}

fn controller() -> Controller {
    Controller::new(BASE_TARGET_S, DEPTH_FLOOR_S, HARD_EXCESS_S, Basis::Arrival)
        .with_calm_zone_ms(CALM_ZONE_MS)
}

impl AudioStage {
    /// An idle stage.
    pub fn new() -> Self {
        Self {
            conv: None,
            controller: controller(),
            state: StageState::Idle,
            target_s: BASE_TARGET_S,
            floor_target_s: BASE_TARGET_S,
            most_target_s: MAX_TARGET_S,
            last_underrun_s: 0.0,
            last_shrink_s: 0.0,
            underruns: 0,
            skips: 0,
            epoch: 0,
            held: vec![0.0; VBAN_BLOCK_SAMPLES],
            held_audio: false,
            held_ts_us: None,
            fade_in_next: false,
            envelope: ArrivalClock::default(),
            lag: LagFilter::default(),
            out: vec![0.0; VBAN_BLOCK_SAMPLES],
            taken: Vec::new(),
            input: Vec::new(),
            output: Vec::new(),
        }
    }

    /// A session on the LAN: [`AudioStage::start_on`] with [`SharePath::Lan`]
    /// (the tests' shorthand; production starts by the session's path).
    #[cfg(test)]
    pub fn start(&mut self, rate_hz: u32, epoch: u64) -> Result<(), String> {
        self.start_on(rate_hz, epoch, SharePath::Lan)
    }

    /// A session with sound at `rate_hz` starts, in the buffer `epoch`, having
    /// come by `path`: buffering, a fresh servo, the path's target (the
    /// counters are kept). `Err` when the converter refuses the rate (the
    /// stage stays as it was).
    pub fn start_on(&mut self, rate_hz: u32, epoch: u64, path: SharePath) -> Result<(), String> {
        self.start_at(rate_hz, epoch, path.start_target_s(), MAX_TARGET_S)
    }

    /// [`AudioStage::start_on`] with the start target itself and the most it
    /// may grow to, s (#415: a web page's sound comes from this PC, so its
    /// buffer is short, and its pictures can wait only so long for it).
    pub fn start_at(
        &mut self,
        rate_hz: u32,
        epoch: u64,
        target_s: f64,
        most_s: f64,
    ) -> Result<(), String> {
        let conv = Converter::drifting(
            rate_hz,
            PROGRAM_RATE,
            VBAN_CHANNELS,
            VBAN_BLOCK_FRAMES,
            Fixed::Output,
        )
        .map_err(|e| e.to_string())?;
        self.input = vec![0.0; conv.input_frames_max() * VBAN_CHANNELS];
        self.output = vec![0.0; conv.output_frames_max() * VBAN_CHANNELS];
        self.conv = Some(conv);
        self.epoch = epoch;
        self.controller = controller();
        self.state = StageState::Buffering;
        self.floor_target_s = target_s;
        self.target_s = self.floor_target_s;
        self.most_target_s = most_s;
        self.envelope = ArrivalClock::default();
        self.lag = LagFilter::default();
        Ok(())
    }

    /// The session ended: the held block fades out at the next step.
    pub fn stop(&mut self) {
        self.conv = None;
        self.state = StageState::Idle;
        self.floor_target_s = BASE_TARGET_S;
        self.target_s = BASE_TARGET_S;
    }

    pub fn state(&self) -> StageState {
        self.state
    }

    pub fn target_s(&self) -> f64 {
        self.target_s
    }

    pub fn status(&self) -> StageStatus {
        StageStatus {
            target_ms: self.target_s * 1000.0,
            ppm: self.controller.ppm(),
            rate_ppm: self.controller.rate_ppm(),
            locked: self.controller.locked(),
            underruns: self.underruns,
            skips: self.skips,
        }
    }

    /// One boundary at `now_s` (the program wall, s): the block that leaves
    /// now (the one made at the last step, the delay line) and the next one
    /// made from `playout`.
    pub fn step(&mut self, now_s: f64, playout: &mut Playout) -> StageOut<'_> {
        let made = self.make(now_s, playout);
        let cut = made.is_none_or(|(_, cut)| cut);
        // The block leaving now: the held one, faded out when nothing (or a
        // cut) follows it.
        self.out.copy_from_slice(&self.held);
        let ts_us = if self.held_audio {
            self.held_ts_us
        } else {
            None
        };
        if self.held_audio && cut {
            fade(&mut self.out, false, FADE_FRAMES);
        }
        match made {
            Some((ts, _)) => {
                std::mem::swap(&mut self.held, &mut self.taken);
                self.held_audio = true;
                self.held_ts_us = ts;
            }
            None => {
                self.held.fill(0.0);
                self.held_audio = false;
                self.held_ts_us = None;
            }
        }
        StageOut {
            samples: &self.out,
            ts_us,
        }
    }

    /// Make the next block into `self.taken`: `Some((its stamp, cut))`, the
    /// cut set after a last-resort skip (the held block fades out, this one
    /// in); `None` = silence.
    fn make(&mut self, now_s: f64, playout: &mut Playout) -> Option<(Option<i64>, bool)> {
        let need = self.conv.as_ref().map(|c| c.input_frames_next())?;
        if playout.epoch() != self.epoch {
            // A newer session or rate, not applied yet: not this stage's sound.
            return None;
        }
        match self.state {
            StageState::Idle => return None,
            StageState::Buffering | StageState::Refilling { .. } => {
                self.note_resumed(now_s, playout, need);
                if playout.depth_s() < self.target_s {
                    return None;
                }
                self.state = StageState::Playing;
                self.fade_in_next = true;
                playout.take_ran_out(); // the gap it names is this one
                self.forget();
                self.controller.restart();
                // Inside the gap (or before the first block) a backlog over
                // the target costs nothing to drop: play on from the target.
                let over = playout.depth_s() - self.target_s;
                playout.skip((over * f64::from(playout.rate())).round() as usize);
            }
            StageState::Playing => {}
        }
        if playout.take_ran_out() {
            self.underrun(now_s);
            return None;
        }
        self.shrink(now_s);
        let rate = f64::from(playout.rate());
        let depth = playout.depth_s() - (self.target_s - BASE_TARGET_S);
        let produced = playout.produced() as f64 / rate;
        let floor = self.floor_s(now_s, playout);
        // Until the lag filter is warm the rate point reads "no drift" (the
        // fit restarts on the first warm point).
        let lag = self
            .lag
            .smooth(now_s, now_s - produced, floor)
            .unwrap_or(0.0);
        let mut cut = false;
        match self.controller.observe(now_s, depth, now_s + lag) {
            Step::Hold(ppm) | Step::Prime { ppm, .. } => self.set_ppm(ppm),
            Step::Recentre { by_s, ppm } if by_s.is_sign_negative() => {
                let excess = ((-by_s) * rate).round() as usize;
                playout.skip(excess);
                self.skips += 1;
                cut = true;
                self.forget();
                self.set_ppm(ppm);
            }
            // Far under a grown target: what is buffered still plays. Only a
            // block that cannot be made is an underrun.
            Step::Recentre { ppm, .. } => self.set_ppm(ppm),
        }
        // Read last: a forgotten history and the correction both move what
        // the next block takes (a wrong count is a refused block).
        let need = self.conv.as_ref().map_or(need, |c| c.input_frames_next());
        if playout.frames() < need {
            self.underrun(now_s);
            return None;
        }
        let delay = self.conv.as_ref().map_or(0, |c| c.delay_frames()) as u64;
        let ts = playout.ts_at(playout.consumed().saturating_sub(delay));
        playout.take(need, &mut self.taken);
        if self.fade_in_next || cut {
            // A start, a resume or a skip: the converter forgot the sound
            // before it (`forget`) and the new input fades in, so no jump
            // reaches its filter (a fade on its output would still carry one).
            self.fade_in_next = false;
            fade(&mut self.taken, true, FADE_FRAMES);
        }
        if let Err(e) = self.convert(need) {
            // Not reached: the count asked for was given. If it ever is, it is
            // a gap like any other: faded, counted, refilled.
            tracing::error!(%e, need, "screen share: the converter refused a block");
            self.underrun(now_s);
            return None;
        }
        Some((ts, cut))
    }

    /// The lag's envelope with the lag at `now_s` noted, s: the stall gate's
    /// floor ([`STALL_GATE_S`]). In µs, the arrival clock's unit.
    fn floor_s(&mut self, now_s: f64, playout: &Playout) -> f64 {
        let produced_us = playout.produced().saturating_mul(1_000_000) / u64::from(playout.rate());
        let now_us = (now_s * 1e6).round() as i64;
        self.envelope.note(now_us, produced_us as i64) as f64 / 1e6
    }

    /// The converter forgets its history (and goes back to its nominal
    /// ratio): before the correction is set and the count is read.
    fn forget(&mut self) {
        if let Some(c) = self.conv.as_mut() {
            c.reset();
        }
    }

    fn set_ppm(&mut self, ppm: f64) {
        if let Some(c) = self.conv.as_mut() {
            // Within ±300 ppm (the controller's bound): never refused.
            let _ = c.set_ppm(ppm);
        }
    }

    /// An underrun: counted, and the buffer refills to the target.
    fn underrun(&mut self, now_s: f64) {
        self.underruns += 1;
        self.last_underrun_s = now_s;
        self.state = StageState::Refilling {
            since_s: now_s,
            resumed: false,
        };
    }

    /// While refilling: the first step with a block's worth buffered again
    /// ends the stall and grows the target by it.
    fn note_resumed(&mut self, now_s: f64, playout: &Playout, need: usize) {
        if let StageState::Refilling { since_s, resumed } = self.state
            && !resumed
            && playout.frames() >= need
        {
            self.target_s = grown_target(self.target_s, now_s - since_s)
                .min(self.most_target_s.max(MAX_TARGET_S));
            self.state = StageState::Refilling {
                since_s,
                resumed: true,
            };
        }
    }

    /// After [`SHRINK_AFTER_S`] clean, one [`SHRINK_STEP_S`] every
    /// [`SHRINK_EVERY_S`] down to the base.
    fn shrink(&mut self, now_s: f64) {
        if now_s - self.last_underrun_s >= SHRINK_AFTER_S
            && now_s - self.last_shrink_s >= SHRINK_EVERY_S
        {
            self.target_s = (self.target_s - SHRINK_STEP_S).max(self.floor_target_s);
            self.last_shrink_s = now_s;
        }
    }

    /// `self.taken` (interleaved, `need` frames) through the converter into
    /// `self.taken` (one program block).
    fn convert(&mut self, need: usize) -> Result<(), String> {
        let conv = self.conv.as_mut().ok_or("no converter")?;
        for (i, frame) in self.taken.as_chunks::<VBAN_CHANNELS>().0.iter().enumerate() {
            for (c, &x) in frame.iter().enumerate() {
                self.input[c * need + i] = f64::from(x);
            }
        }
        let max_out = conv.output_frames_max();
        let (_, made) = conv
            .process(&self.input, need, &mut self.output, max_out)
            .map_err(|e| e.to_string())?;
        if made != VBAN_BLOCK_FRAMES {
            return Err(format!("{made} frames, not a block"));
        }
        self.taken.resize(VBAN_BLOCK_SAMPLES, 0.0);
        let frames = self.taken.as_chunks_mut::<VBAN_CHANNELS>().0.iter_mut();
        for (i, frame) in frames.enumerate() {
            for (c, y) in frame.iter_mut().enumerate() {
                *y = self.output[c * max_out + i] as f32;
            }
        }
        Ok(())
    }
}

/// The notebook's lag behind our clock (`now − produced`, s), smoothed: an
/// exponential mean over [`LAG_TAU_S`]. The raw lag saws by a chunk (10 ms)
/// and by how the page's socket batches the sound (±35 ms measured; a third
/// of a second is the gate's room), and jitters with the network (TCP
/// delays a chunk by up to its whole jitter), which in a window's first and
/// last points reads as a stall and keeps the rate fit from locking; the
/// mean keeps the slope (the clock's rate) and loses the noise.
///
/// A delivery stall is left out: a lag more than [`STALL_GATE_S`] over the
/// arrival envelope holds the mean, and its clock moves on, so the first
/// lag after it weighs one step, not the stall. Taken in (#360), a stall
/// raised the mean within a window or two, a rise the rate fit re-based
/// away, while its return took the time constant and stayed in the fit as
/// a slope (for a notebook at −69 ppm: −330 ppm at 1 s a minute and −455
/// at 1.4 s in the stage's sim, −440 / −1300 at 1 / 2 s in the scratch
/// model; the owner's share read −1500).
///
/// A lasting step (a page frozen past its 1 s fill, a fill not taken back)
/// is a level: once the envelope moved too (the lag no longer over the
/// gate), a lag more than the gate from the mean moves the mean by the
/// envelope's step, keeping its place over it. Taken in as a ramp, a 2 s
/// step read +186 ppm; snapped to the one lag it read +491 (the lag sits
/// anywhere in its saw). The envelope alone is no lag to fit: it moves in
/// whole steps of a boundary (33 ms), and those steps' timing is all it
/// carries of the drift.
#[derive(Debug, Default)]
pub struct LagFilter {
    first_s: Option<f64>,
    /// The last lag's time, the mean and the envelope then.
    last: Option<(f64, f64, f64)>,
}

/// The lag filter's time constant, s.
pub const LAG_TAU_S: f64 = 20.0;
/// The mean is used only this long after its first lag (two time
/// constants): until then it still moves from where it started (the start's
/// burst), a slope the rate fit would lock onto.
pub const LAG_WARMUP_S: f64 = 40.0;

/// A lag this far over the arrival envelope is a stall's, s: over the
/// pictures' saw at 3 fps (a third of a second) and the network's jitter.
pub const STALL_GATE_S: f64 = 0.5;

impl LagFilter {
    /// Add the lag at `t` (`floor`: the arrival envelope); the smoothed lag
    /// once warm ([`LAG_WARMUP_S`]), else `None`.
    pub fn smooth(&mut self, t: f64, lag: f64, floor: f64) -> Option<f64> {
        let first = *self.first_s.get_or_insert(t);
        let mean = match self.last {
            Some((_, mean, _)) if lag - floor > STALL_GATE_S => mean,
            // A lasting step, the envelope moved with it: the mean moves by
            // the envelope's step and keeps its place over it.
            Some((_, mean, was)) if (lag - mean).abs() > STALL_GATE_S => mean + (floor - was),
            Some((at, mean, _)) => {
                let k = ((t - at) / LAG_TAU_S).clamp(0.0, 1.0);
                mean + k * (lag - mean)
            }
            None => lag,
        };
        self.last = Some((t, mean, floor));
        (t - first >= LAG_WARMUP_S).then_some(mean)
    }
}

/// A linear fade over `len` frames (at most the block): `fade_in` at the
/// block's start (0 → 1), else at its end (1 → 0).
pub fn fade(block: &mut [f32], fade_in: bool, len: usize) {
    let frames = block.len() / VBAN_CHANNELS;
    let n = len.min(frames);
    for k in 0..n {
        let gain = k as f32 / n as f32;
        let frame = if fade_in { k } else { frames - 1 - k };
        for c in 0..VBAN_CHANNELS {
            block[frame * VBAN_CHANNELS + c] *= gain;
        }
    }
}

#[cfg(test)]
#[path = "audio_stage_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "audio_stage_sim_tests.rs"]
mod sim_tests;

#[cfg(test)]
#[path = "audio_stage_rate_tests.rs"]
mod rate_tests;

#[cfg(test)]
#[path = "audio_stage_unit_tests.rs"]
mod unit_tests;

/// #360: the target after a stall. The stall lasted the depth that ran out
/// (the target) plus the gap that followed, so a target grown by the gap
/// alone equals the stall and the next one of that length gaps again. It
/// covers the whole stall with [`STALL_HEADROOM`], at most [`MAX_TARGET_S`]
/// (the target is never under [`BASE_TARGET_S`], so it always grows by at
/// least half of that).
fn grown_target(target_s: f64, gap_s: f64) -> f64 {
    ((target_s + gap_s) * STALL_HEADROOM).min(MAX_TARGET_S)
}
