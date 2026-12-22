//! #387 — the clock both of the live preview's encoder inputs are counted on:
//! SongPlayer's monotonic clock without the gaps of the tap.
//!
//! Why: nothing is written to the encoder while no new picture comes (a pause,
//! a seek, nobody watching inside the viewer TTL; #221 A1), but both inputs
//! used to count the gap: the next picture first filled every missed slot and
//! the audio feeder padded the same time with silence. A 4.8 s pause so left
//! the encoder as one burst of ~380 KB. On a 1 Mb/s link that is a round trip
//! of 3.8 s, past the browser shim's 3 s rule: it reconnected and the picture
//! was held (measured with `scripts/preview_latency_repro.py --pause-ms` and
//! the real shim in Chrome).
//!
//! [`MediaClock`] cuts every gap to its first [`GAP_HOLD_US`]: it then stands
//! still until the next picture and runs on from there. The video feeder tells
//! it what it does, and both feeders place everything by it
//! (`preview_video_clock::VideoClock`, `preview_audio_hold::AudioHold`), so
//! both inputs skip exactly the same time and stay in sync, whatever the
//! pause's length. Media time then runs behind the wall by the time skipped;
//! nothing reads the difference (the lag beacon counts produced fragments, the
//! shim chases the end of its own buffer).
//!
//! **A write that blocks is not a gap.** While ffmpeg opens and probes its
//! audio input it reads no video, so the video write blocks. A clock that froze
//! then would hold back the very audio ffmpeg waits for: a deadlock, 10 of 36
//! encoder starts of the prototype. The clock therefore freezes only while the
//! video feeder is idle, never between [`MediaClock::writing`] and
//! [`MediaClock::written`].
//!
//! **Nor does it freeze before the child's first output**
//! ([`MediaClock::output`]). ffmpeg writes its init only with over a second of
//! audio, so a pause that began in the first ~0.4 s left it without one until
//! play resumed. The clock runs until the init (~1 s) and holds from there; the
//! resume then brings up to ~40 pictures, a round trip of 1.2 s at 1 Mb/s.
//!
//! Units: µs since the child run started (`preview_encoder::run_child`).

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// How much of a gap with no new picture both inputs still count (µs). It
/// bounds what the next picture fills at once to 13 slots (once the child has
/// produced output), and is far above
/// any source's frame period and the usual decode jitter, which are filled as
/// before (#221).
pub const GAP_HOLD_US: u64 = 500_000;

/// The stretch of running time since the last gap that was cut.
#[derive(Debug, Clone, Copy)]
struct Stretch {
    /// When the clock froze before this stretch.
    froze_us: u64,
    /// The media time it stood at while frozen, and at which it ran on.
    media_us: u64,
    /// When the next picture started it again.
    resumed_us: u64,
    /// The video feeder's last canvas or finished write.
    last_us: u64,
}

/// The media clock (see the module doc). Pure.
#[derive(Debug, Default)]
pub struct MediaClock {
    /// `None` until the first canvas: the clock is then the monotonic one.
    stretch: Option<Stretch>,
    /// Whether the video feeder is inside a write.
    writing: bool,
    /// Whether the child has produced any output.
    output: bool,
}

impl MediaClock {
    /// When the clock freezes unless a canvas comes first.
    fn edge_us(&self, stretch: &Stretch) -> u64 {
        if self.writing || !self.output {
            u64::MAX
        } else {
            stretch.last_us + GAP_HOLD_US
        }
    }

    /// The video feeder received a canvas at `at_us`: a frozen clock runs on
    /// from here. Returns how much of the gap was cut (µs), 0 for none.
    pub fn canvas(&mut self, at_us: u64) -> u64 {
        let Some(old) = self.stretch else {
            self.stretch = Some(Stretch {
                froze_us: at_us,
                media_us: at_us,
                resumed_us: at_us,
                last_us: at_us,
            });
            return 0;
        };
        let edge = self.edge_us(&old);
        let cut = at_us.saturating_sub(edge);
        self.stretch = Some(if cut == 0 {
            Stretch {
                last_us: at_us.max(old.last_us),
                ..old
            }
        } else {
            Stretch {
                froze_us: edge,
                media_us: old.media_us + (edge - old.resumed_us),
                resumed_us: at_us,
                last_us: at_us,
            }
        });
        cut
    }

    /// The video feeder starts a write: however long it blocks, the clock
    /// runs.
    pub fn writing(&mut self) {
        self.writing = true;
    }

    /// The write ended at `at_us`: the feeder waits for a canvas again.
    pub fn written(&mut self, at_us: u64) {
        self.writing = false;
        if let Some(stretch) = &mut self.stretch {
            stretch.last_us = at_us;
        }
    }

    /// The child produced output at `at_us`; only the first call counts.
    pub fn output(&mut self, at_us: u64) {
        if self.output {
            return;
        }
        self.output = true;
        if let Some(stretch) = &mut self.stretch {
            stretch.last_us = stretch.last_us.max(at_us);
        }
    }

    /// Whether the child has produced any output.
    pub fn has_output(&self) -> bool {
        self.output
    }

    /// The media time of `t_us`. An instant from before the last cut gap (an
    /// audio block that waited through it) keeps its place before the gap.
    pub fn media_us(&self, t_us: u64) -> u64 {
        match &self.stretch {
            None => t_us,
            Some(s) if t_us >= s.resumed_us => {
                s.media_us + (t_us.min(self.edge_us(s)) - s.resumed_us)
            }
            Some(s) => s.media_us.saturating_sub(s.froze_us.saturating_sub(t_us)),
        }
    }
}

/// One encoder run's [`MediaClock`], shared by its two feeder threads.
#[derive(Debug)]
pub struct SharedMediaClock {
    base: Instant,
    clock: Mutex<MediaClock>,
}

impl SharedMediaClock {
    /// A clock that counts from `base`.
    pub fn new(base: Instant) -> Self {
        Self {
            base,
            clock: Mutex::new(MediaClock::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, MediaClock> {
        self.clock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// µs since the base (0 for an instant before it).
    fn us(&self, t: Instant) -> u64 {
        t.saturating_duration_since(self.base).as_micros() as u64
    }

    /// [`MediaClock::canvas`] at `at`.
    pub fn canvas(&self, at: Instant) -> u64 {
        self.lock().canvas(self.us(at))
    }

    /// [`MediaClock::writing`].
    pub fn writing(&self) {
        self.lock().writing();
    }

    /// [`MediaClock::written`] at `at`.
    pub fn written(&self, at: Instant) {
        self.lock().written(self.us(at));
    }

    /// [`MediaClock::output`] at `at`.
    pub fn output(&self, at: Instant) {
        self.lock().output(self.us(at));
    }

    /// [`MediaClock::has_output`].
    pub fn has_output(&self) -> bool {
        self.lock().has_output()
    }

    /// [`MediaClock::media_us`] of `t`.
    pub fn media_us(&self, t: Instant) -> u64 {
        self.lock().media_us(self.us(t))
    }
}

#[cfg(test)]
#[path = "preview_media_clock_tests.rs"]
mod tests;
