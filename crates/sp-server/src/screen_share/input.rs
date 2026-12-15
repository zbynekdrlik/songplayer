//! #360: the `share-input` grid thread — the share as program source `-3`
//! "Zdieľanie NB", one pair per boundary, on the NDI input's pattern
//! (`playback/ndi_input.rs`: its `grid_step`, `touch`, `offer`).
//!
//! Every boundary, whether the source is on program or not (the share plays
//! on in real time, so a cut to it is at once in step):
//!
//! 1. a new session (its generation) restarts the sound stage at the
//!    session's rate, an ended one stops it (the held block fades out);
//! 2. the stage gives this boundary's block and the capture stamp of the
//!    sound in it ([`AudioStage::step`]); while no sound leaves (none shared,
//!    buffering, none delivered) the arrival clock less the target is the
//!    stamp, so the picture never waits for a sound that does not come;
//! 3. the newest decoded picture captured by then is taken (the last one
//!    held otherwise);
//! 4. while the source can own a program boundary the pair is offered,
//!    stamped on the boundary: the picture (or the input's own black
//!    standby while none is decoded yet or nobody shares) and the block.
//!    `live` only with a sharer and a picture (#215's cue gate).

use std::sync::Arc;

use sp_core::config::PROGRAM_SHARE_ID;
use sp_core::genlock::{GENLOCK_GRID_FPS, floor_boundary_100ns};
use sp_ndi::AudioFrame;
use tracing::{info, warn};

use super::audio_stage::{AudioStage, StageState};
use super::video::Picture as SharePicture;
use super::{InputFigures, ShareShared};
use crate::playback::frame_buf::SharedFrame;
use crate::playback::ndi_input::{InputGridStep, grid_step};
use crate::playback::picture::Picture;
use crate::playback::program_bus::ProgramBus;
use crate::playback::submit_handoff::SubmitJob;
use crate::playback::vban_out::VbanClock;
use crate::playback::vban_packet::{VBAN_CHANNELS, VBAN_SAMPLE_RATE_HZ};

/// The input's boundary service (module doc); owned by the input thread.
pub struct ShareInput {
    shared: Arc<ShareShared>,
    stage: AudioStage,
    /// The session generation applied (`None`: nobody) and its buffer.
    applied: Option<u64>,
    applied_epoch: Option<u64>,
    /// The stage's faults already logged: underruns, skips.
    logged: (u64, u64),
    has_audio: bool,
    /// The session's path's start target, s: a sound-less share places its
    /// pictures at this delay too (#360 review).
    path_delay_s: f64,
    current: Option<SharePicture>,
    standby: SharedFrame,
    standby_w: u32,
    standby_h: u32,
    samples: Vec<f32>,
    boundaries: u64,
    resyncs: u64,
    shown: u64,
}

impl ShareInput {
    /// The standby black is `standby_w × standby_h` NV12.
    pub fn new(shared: Arc<ShareShared>, standby_w: u32, standby_h: u32) -> Self {
        let y = standby_w as usize * standby_h as usize;
        let mut black = vec![16u8; y];
        black.resize(y + y / 2, 128);
        Self {
            shared,
            stage: AudioStage::new(),
            applied: None,
            applied_epoch: None,
            logged: (0, 0),
            has_audio: false,
            path_delay_s: super::audio_stage::BASE_TARGET_S,
            current: None,
            standby: SharedFrame::new(black),
            standby_w,
            standby_h,
            samples: Vec::new(),
            boundaries: 0,
            resyncs: 0,
            shown: 0,
        }
    }

    /// A run of missed boundaries was skipped (the loop's resync).
    pub fn note_resync(&mut self) {
        self.resyncs += 1;
    }

    /// Apply a session change (module doc step 1).
    fn apply_session(&mut self) {
        let session = self.shared.session();
        let generation = session.as_ref().map(|s| s.generation);
        let epoch = session.as_ref().map(|s| s.epoch);
        if epoch == self.applied_epoch {
            return;
        }
        if generation != self.applied {
            self.current = None;
        }
        self.applied = generation;
        self.applied_epoch = epoch;
        // Whatever comes, the sound before it fades out.
        self.stage.stop();
        match session {
            Some(s) => {
                self.has_audio = s.audio_rate.is_some();
                self.path_delay_s = s.path.start_target_s();
                info!(generation = s.generation, sharer = %s.name, rate = ?s.audio_rate, path = ?s.path, "screen share: session on the input");
                if let Some(rate) = s.audio_rate
                    && let Err(e) = self.stage.start_on(rate, s.epoch, s.path)
                {
                    warn!(rate, %e, "screen share: the sound's rate is refused — no sound this session");
                    self.has_audio = false;
                }
            }
            None => {
                info!("screen share: the session left the input");
                self.has_audio = false;
                self.path_delay_s = super::audio_stage::BASE_TARGET_S;
            }
        }
    }

    /// Service boundary `boundary_100ns` (module doc).
    pub fn service(&mut self, boundary_100ns: i64, bus: &ProgramBus) {
        self.boundaries += 1;
        self.apply_session();
        let now_s = boundary_100ns as f64 / 1e7;
        let audio_ts = {
            let mut playout = self.shared.playout();
            let out = self.stage.step(now_s, &mut playout);
            self.samples.clear();
            self.samples.extend_from_slice(out.samples);
            out.ts_us
        };
        // No sound leaving (none announced, buffering, none delivered at all):
        // the pictures go by their arrival, at the delay the sound would have.
        let play_ts = audio_ts.filter(|_| self.has_audio).or_else(|| {
            self.applied?;
            // #360 review: a sound-less share waits its path's delay too.
            let delay_s = self.stage.target_s().max(self.path_delay_s);
            let delay_us = (delay_s * 1e6) as i64;
            self.shared.arrival_play_ts(boundary_100ns / 10, delay_us)
        });
        if let Some(ts) = play_ts {
            let due = self.shared.video().take_due(ts);
            if let Some(p) = due {
                self.shown += 1;
                self.current = Some(p);
                self.shared.wake_decoder();
            }
        }
        self.publish();
        if !bus.touch(PROGRAM_SHARE_ID, boundary_100ns) {
            return;
        }
        let live = self.applied.is_some() && self.current.is_some();
        let (w, h, video) = match &self.current {
            Some(p) => (p.width, p.height, p.nv12.clone()),
            None => (self.standby_w, self.standby_h, self.standby.clone()),
        };
        let job = SubmitJob {
            width: w,
            height: h,
            stride: w,
            video: Picture::Cpu(video),
            audio: vec![AudioFrame {
                data: self.samples.clone(),
                channels: VBAN_CHANNELS as u32,
                sample_rate: VBAN_SAMPLE_RATE_HZ as u32,
                timecode_100ns: None,
            }],
            video_tc_100ns: boundary_100ns,
            audio_tc_100ns: boundary_100ns,
            live,
            media_pts_100ns: None,
            blend: None,
        };
        bus.offer(PROGRAM_SHARE_ID, job);
    }

    fn publish(&mut self) {
        let status = self.stage.status();
        if self.logged != (status.underruns, status.skips) {
            self.logged = (status.underruns, status.skips);
            warn!(
                underruns = status.underruns,
                skips = status.skips,
                target_ms = status.target_ms,
                "screen share: a gap in the sound (the buffer ran out, or a backlog was skipped)"
            );
        }
        let state = match self.stage.state() {
            StageState::Idle if self.applied.is_some() => StageState::Playing,
            s => s,
        };
        self.shared.set_input(InputFigures {
            state: state.as_str(),
            target_ms: status.target_ms,
            ppm: status.ppm,
            rate_ppm: status.rate_ppm,
            locked: status.locked,
            underruns: status.underruns,
            skips: status.skips,
            shown: self.shown,
            boundaries: self.boundaries,
            resyncs: self.resyncs,
        });
    }
}

/// The thread body: service every grid boundary on `clock` (the program
/// wall domain) until the shared stop flag is set.
pub fn run_share_loop(input: &mut ShareInput, bus: &ProgramBus, clock: &mut dyn VbanClock) {
    let shared = input.shared.clone();
    shared.set_running(true);
    let mut last: Option<i64> = None;
    while !shared.is_stopped() {
        let now = clock.now_100ns();
        let from = *last.get_or_insert_with(|| floor_boundary_100ns(now, GENLOCK_GRID_FPS));
        match grid_step(now, from) {
            InputGridStep::Wait(d) => clock.sleep_100ns(d),
            InputGridStep::Relatch => {
                warn!("screen share: clock stepped back — re-latching the grid");
                last = None;
            }
            InputGridStep::Service { boundary, resync } => {
                if resync {
                    input.note_resync();
                    warn!("screen share: > 8 boundaries missed — resync");
                }
                input.service(boundary, bus);
                last = Some(boundary);
            }
        }
    }
    shared.set_running(false);
    info!("screen share: input stopped");
}

/// Start the share's two threads on Windows (`share-input` on the grid,
/// `share-decode` on Media Foundation); nothing elsewhere (no program
/// sender, no decoder).
#[cfg_attr(test, mutants::skip)]
pub fn start_share(bus: Arc<ProgramBus>) {
    #[cfg(windows)]
    spawn_threads(bus);
    #[cfg(not(windows))]
    let _ = bus;
}

#[cfg(windows)]
#[cfg_attr(test, mutants::skip)]
fn spawn_threads(bus: Arc<ProgramBus>) {
    use crate::playback::program_output::{PROGRAM_STANDBY_H, PROGRAM_STANDBY_W};
    use crate::playback::vban_out::WallVbanClock;
    use crate::playback::wallclock::WallClock;
    let shared = bus.share().clone();
    let decode = std::thread::Builder::new()
        .name("share-decode".into())
        .spawn(move || {
            super::decode::run_decode_loop(&shared, &sp_decoder::h264::open_h264_decoder)
        });
    if let Err(e) = decode {
        tracing::error!(%e, "screen share: spawning the decode thread failed");
    }
    let spawned = std::thread::Builder::new()
        .name("share-input".into())
        .spawn(move || {
            crate::playback::pipeline_paced::request_high_res_timer();
            crate::playback::mmcss::raise_thread_priority("share-input");
            let shared = bus.share().clone();
            let mut input = ShareInput::new(shared, PROGRAM_STANDBY_W, PROGRAM_STANDBY_H);
            let mut clock = WallVbanClock::new(WallClock::system());
            run_share_loop(&mut input, &bus, &mut clock);
        });
    if let Err(e) = spawned {
        tracing::error!(%e, "screen share: spawning the input thread failed");
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
