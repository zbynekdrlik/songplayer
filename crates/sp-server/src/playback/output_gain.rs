//! #403: one output's gain after the program's limiter (the owner's ruling,
//! #403 comment 7768808677). The fan-out (`audio_out.rs`) keeps one
//! [`GainStage`] per output id and the program's NDI audio one of its own;
//! each takes the program's limited block and hands its output a copy at its
//! own level.
//!
//! - **0 dB is bit-identical by construction**: a stage at unity, with no
//!   ramp running and its limiter at rest, passes the block it is given
//!   ([`GainStage::apply`] returns the same `Arc`, no arithmetic).
//! - **A gain change ramps** linearly in the linear domain over
//!   [`GAIN_RAMP_FRAMES`] (50 ms at 48 kHz, the playlist volume's ramp,
//!   `playlist_fx_dsp.rs`), from the gain it plays to the new one; a change
//!   during a ramp starts from where it is. A new stage starts AT its gain.
//! - **Above 0 dB a limiter of its own** (`sp_decoder::PeakLimiter`, the
//!   program's 0.98 ceiling) keeps the output from clipping. It runs on every
//!   block the stage touches, but its input is the program limiter's (≤ 0.98),
//!   so it acts only where a frame's gain is over 1: at or below 0 dB it is at
//!   rest and changes no sample. A stage goes back to passing blocks through
//!   only once that limiter is at rest (never mid-tail).
//! - Silence (a standby block) moves the ramp and the limiter's tail in step
//!   with time; its output stays silence.

use std::sync::Arc;

use sp_core::output_gain::db_to_linear;
use sp_decoder::PeakLimiter;
use sp_ndi::AudioFrame;

use crate::playback::audio_out_block::ProgramBlock;
use crate::playback::playlist_fx_dsp::FX_RAMP_FRAMES;
use crate::playback::vban_packet::{VBAN_BLOCK_FRAMES, VBAN_CHANNELS, VBAN_SAMPLE_RATE_HZ};

/// Frames a gain change lasts: 50 ms at 48 kHz (the playlist volume's ramp).
pub const GAIN_RAMP_FRAMES: u32 = FX_RAMP_FRAMES;

/// One output's running gain.
#[derive(Debug, Clone)]
pub struct GainStage {
    /// The gain asked for, dB.
    target_db: f64,
    /// The gain the next frame plays at (linear).
    gain: f64,
    /// Where the ramp ends (linear).
    target: f64,
    /// The ramp's step per frame.
    step: f64,
    /// Frames the ramp has left (0: at the target).
    ramp_left: u32,
    limiter: PeakLimiter,
}

impl GainStage {
    /// A stage already at `db` (a new output starts at its gain).
    pub fn at(db: f64) -> Self {
        let gain = db_to_linear(db);
        Self {
            target_db: db,
            gain,
            target: gain,
            step: 0.0,
            ramp_left: 0,
            limiter: PeakLimiter::new(VBAN_SAMPLE_RATE_HZ as u32),
        }
    }

    /// The gain asked for, dB.
    pub fn target_db(&self) -> f64 {
        self.target_db
    }

    /// Frames this stage's own limiter scaled since the stage was built:
    /// its work above 0 dB, on the status (#403 review item 6).
    pub fn limited_frames(&self) -> u64 {
        self.limiter.limited_frames()
    }

    /// Ask for `db`: the gain ramps there from where it plays. The same gain
    /// again changes nothing (a running ramp runs on).
    pub fn set_target_db(&mut self, db: f64) {
        if db == self.target_db {
            return;
        }
        self.target_db = db;
        self.target = db_to_linear(db);
        self.step = (self.target - self.gain) / f64::from(GAIN_RAMP_FRAMES);
        self.ramp_left = GAIN_RAMP_FRAMES;
    }

    /// The samples pass untouched: unity, no ramp, the limiter at rest.
    pub fn is_passthrough(&self) -> bool {
        self.ramp_left == 0 && self.gain == 1.0 && self.limiter.at_rest()
    }

    /// One frame of the ramp.
    fn step_ramp(&mut self) {
        if self.ramp_left > 0 {
            self.ramp_left -= 1;
            self.gain = if self.ramp_left == 0 {
                self.target
            } else {
                self.gain + self.step
            };
        }
    }

    /// Run `samples` (interleaved, `channels` ≥ 1 per frame) in place: each
    /// frame at the ramp's gain, then the limiter over the whole run.
    pub fn run(&mut self, samples: &mut [f32], channels: usize) {
        for frame in samples.chunks_mut(channels) {
            for s in frame.iter_mut() {
                *s = (f64::from(*s) * self.gain) as f32;
            }
            self.step_ramp();
        }
        self.limiter.process(samples, channels);
    }

    /// `frames` of silence go by: the ramp moves and the limiter's tail
    /// decays as if they had played.
    pub fn advance(&mut self, frames: usize) {
        let mut silent = [0.0_f32];
        for _ in 0..frames {
            self.step_ramp();
            self.limiter.process(&mut silent, 1);
        }
    }

    /// The output's copy of `block`: the same block while the stage passes
    /// through (bit-identical, no copy), else a gained copy; silence stays
    /// silence and moves the stage one block on.
    pub fn apply(&mut self, block: &ProgramBlock) -> ProgramBlock {
        if self.is_passthrough() {
            return block.clone();
        }
        let Some(samples) = &block.samples else {
            self.advance(VBAN_BLOCK_FRAMES);
            return block.clone();
        };
        let mut gained = samples.to_vec();
        self.run(&mut gained, VBAN_CHANNELS);
        ProgramBlock {
            samples: Some(Arc::from(gained)),
            ..block.clone()
        }
    }

    /// NDI's audio of one boundary, in place (`None`: the standby silence,
    /// one block of time).
    pub fn apply_frames(&mut self, frames: Option<&mut [AudioFrame]>) {
        if self.is_passthrough() {
            return;
        }
        match frames {
            None => self.advance(VBAN_BLOCK_FRAMES),
            Some(frames) => {
                for frame in frames {
                    let channels = (frame.channels as usize).max(1);
                    self.run(&mut frame.data, channels);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "output_gain_tests.rs"]
mod tests;
