//! #425: the `SP-program` sender's thread stood still for 0.7 to 2 s a few
//! times (its queue filled, the oldest boundaries went) and nothing said
//! where. [`LoopWatch`] takes the time of every step of its loop; a step over
//! [`SLOW`] is in the log with its name.

use std::time::{Duration, Instant};

use tracing::warn;

use crate::playback::stat_window::WarnLimiter;
use crate::playback::submitter::NdiCalls;

/// A step longer than this is slow: over one boundary's time (33 ms).
pub const SLOW: Duration = Duration::from_millis(50);
/// At most one line in this time for each step, in 100 ns.
const WARN_EVERY_100NS: i64 = 10 * 10_000_000;

/// The steps of the loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// `follow_ndi`: the NDI span's change.
    Follow,
    /// The wait for a boundary, beyond the time asked for.
    Take,
    /// The boundary's picture and its NDI submit.
    Serve,
    /// Everything else of one pass: the clock's ticks, the bus's lock, the
    /// marks.
    Rest,
    /// `NDIlib_send_get_no_connections`, once a second.
    Receivers,
}

/// A slow step to log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlowStep {
    pub step: Step,
    pub took: Duration,
    /// Slow ones of this step held back since the line before.
    pub suppressed: u64,
}

/// The loop's watch, one limiter for each step.
#[derive(Debug, Default)]
pub struct LoopWatch {
    /// What the pass's steps took so far.
    timed: Duration,
    /// The pass's longest step so far, beyond the wait it asked for (#432).
    longest: Duration,
    limiters: [WarnLimiter; 5],
}

impl LoopWatch {
    /// `step` took `took`, ended at `at_100ns`: the line to log, if any.
    pub fn observe(&mut self, step: Step, took: Duration, at_100ns: i64) -> Option<SlowStep> {
        if took <= SLOW {
            return None;
        }
        let suppressed = self.limiters[step as usize].admit(at_100ns, WARN_EVERY_100NS)?;
        Some(SlowStep {
            step,
            took,
            suppressed,
        })
    }

    /// Run `f` as `step`, which may wait `asked` of its own; log it if slow.
    pub fn time<R>(&mut self, step: Step, asked: Duration, now: i64, f: impl FnOnce() -> R) -> R {
        let start = Instant::now();
        let result = f();
        let took = start.elapsed();
        self.timed += took;
        let over = took.saturating_sub(asked);
        self.longest = self.longest.max(over);
        self.log(step, over, now);
        result
    }

    /// A boundary was served: `took` in all, `calls` of it in the NDI library.
    pub fn served(&mut self, took: Duration, calls: NdiCalls, now: i64) {
        self.timed += took;
        self.longest = self.longest.max(took);
        if let Some(slow) = self.observe(Step::Serve, took, now) {
            warn!(
                step = ?slow.step,
                took_ms = took.as_millis() as u64,
                ndi_audio_ms = calls.audio.as_millis() as u64,
                ndi_video_ms = calls.video.as_millis() as u64,
                own_ms = took.saturating_sub(calls.audio + calls.video).as_millis() as u64,
                suppressed = slow.suppressed,
                "program output: the sender's thread stood still in one step (#425)"
            );
        }
    }

    /// One pass of the loop ended, `pass` long: what no step was timed for is
    /// its rest. The longest the thread stood in one step of it (#432).
    pub fn end_pass(&mut self, pass: Duration, now: i64) -> Duration {
        let rest = pass.saturating_sub(std::mem::take(&mut self.timed));
        self.log(Step::Rest, rest, now);
        std::mem::take(&mut self.longest).max(rest)
    }

    fn log(&mut self, step: Step, took: Duration, now: i64) {
        if let Some(slow) = self.observe(step, took, now) {
            warn!(
                step = ?slow.step,
                took_ms = slow.took.as_millis() as u64,
                suppressed = slow.suppressed,
                "program output: the sender's thread stood still in one step (#425)"
            );
        }
    }
}

#[cfg(test)]
#[path = "program_loop_watch_tests.rs"]
mod tests;
