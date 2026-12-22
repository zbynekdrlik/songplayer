//! What the sound callback delivered: blocks, holes in time, silence, and
//! for a page that plays a steady sine, whether the sine is whole.

use serde::{Deserialize, Serialize};

use crate::frames::{Spread, spread};

/// Below this RMS (-80 dBFS) a block is silence.
const SILENCE_RMS: f64 = 1e-4;
/// A steady sine obeys `x[n] = 2cos(w)x[n-1] - x[n-2]`. A sample further off
/// than this share of the peak is a break in it.
const BREAK_SHARE: f64 = 0.05;
/// Samples after a break that belong to the same one.
const BREAK_HOLD: u32 = 32;
/// Blocks at the start of a run in which breaks are not counted.
const START_BLOCKS: u64 = 2;
/// A cycle counts only when the wave went below zero by this share of the peak:
/// a block that is partly silent holds a resampler's noise around zero.
const ARM_SHARE: f64 = 0.25;
/// Breaks whose place is reported.
const MAX_PLACES: usize = 20;
/// The sound that is kept for `sound.wav`, in seconds.
const KEEP_SECONDS: usize = 60;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToneStats {
    pub wanted_hz: f64,
    pub measured_hz: f64,
    /// Jumps inside the sine: lost, doubled or damaged samples.
    pub breaks: u64,
    /// Where the first ones are, in seconds of sound.
    pub break_at_s: Vec<f64>,
    /// Times the sine stopped and came back.
    pub dropouts: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SoundStats {
    pub streams: u64,
    pub sample_rate: u32,
    pub channels: u32,
    pub blocks: u64,
    pub seconds: f64,
    /// Blocks whose time stamp does not follow the block before.
    pub time_gaps: u64,
    pub arrival_ms: Spread,
    /// Blocks that came more than two block lengths after the one before.
    pub late_blocks: u64,
    pub silent_blocks: u64,
    pub peak: f64,
    pub tone: Option<ToneStats>,
}

#[derive(Debug, Default)]
struct Sine {
    stats: ToneStats,
    /// `2cos(w)`.
    factor: f64,
    rate: f64,
    history: Option<(f64, f64)>,
    hold: u32,
    heard: bool,
    /// Blocks of this run so far.
    blocks: u64,
    /// The wave has been well below zero since the last counted cycle.
    armed: bool,
    cycles: u64,
    cycles_at: Option<(f64, f64)>,
    /// Cycles and samples of the runs that ended.
    done: (f64, f64),
}

impl Sine {
    fn new(hz: f64, rate: u32) -> Self {
        Self {
            stats: ToneStats {
                wanted_hz: hz,
                ..ToneStats::default()
            },
            factor: 2.0 * (std::f64::consts::TAU * hz / f64::from(rate)).cos(),
            rate: f64::from(rate),
            ..Self::default()
        }
    }

    fn end_run(&mut self) {
        if let Some((from, to)) = self.cycles_at.take() {
            self.done.0 += self.cycles as f64;
            self.done.1 += to - from;
        }
        self.cycles = 0;
        self.armed = false;
        self.blocks = 0;
        self.history = None;
    }

    fn push(&mut self, samples: &[f32], first: u64, peak: f64) {
        if self.history.is_none() && self.heard {
            self.stats.dropouts += 1;
        }
        self.heard = true;
        // A tone that begins is a step, and the resampler rings around it,
        // which can start in the block before: neither is a break.
        let starts = self.blocks < START_BLOCKS;
        self.blocks += 1;
        for (i, &x) in samples.iter().enumerate() {
            let x = f64::from(x);
            if let Some((a, b)) = self.history {
                let off = (x - self.factor * b + a).abs();
                self.hold = self.hold.saturating_sub(1);
                if !starts && off > BREAK_SHARE * peak && self.hold == 0 {
                    self.stats.breaks += 1;
                    if self.stats.break_at_s.len() < MAX_PLACES {
                        let at = (first + i as u64) as f64 / self.rate;
                        self.stats.break_at_s.push(at);
                    }
                    self.hold = BREAK_HOLD;
                }
                self.armed |= b < -ARM_SHARE * peak;
                if self.armed && b < 0.0 && x >= 0.0 {
                    self.armed = false;
                    let at = first as f64 + i as f64 - x / (x - b);
                    match &mut self.cycles_at {
                        Some((_, to)) => {
                            *to = at;
                            self.cycles += 1;
                        }
                        none => *none = Some((at, at)),
                    }
                }
            }
            self.history = Some((self.history.map_or(x, |h| h.1), x));
        }
    }
}

/// Fed by the sound callback, one block at a time.
#[derive(Debug, Default)]
pub struct SoundMeter {
    stats: SoundStats,
    tone_hz: Option<f64>,
    sine: Option<Sine>,
    frames: u64,
    /// The block before: arrival, time stamp and length in ms.
    before: Option<(u64, i64, f64)>,
    arrivals: Vec<f64>,
    /// The first channel from the start on.
    kept: Vec<f32>,
}

impl SoundMeter {
    pub fn new(tone_hz: Option<f64>) -> Self {
        Self {
            tone_hz,
            ..Self::default()
        }
    }

    pub fn start(&mut self, sample_rate: u32, channels: u32) {
        self.stats.streams += 1;
        self.stats.sample_rate = sample_rate;
        self.stats.channels = channels;
        self.before = None;
        if let Some(sine) = &mut self.sine {
            sine.end_run();
        } else {
            self.sine = self.tone_hz.map(|hz| Sine::new(hz, sample_rate.max(1)));
        }
    }

    /// One block's first channel; `pts_ms` is CEF's time stamp.
    pub fn block(&mut self, at_us: u64, pts_ms: i64, samples: &[f32]) {
        let rate = f64::from(self.stats.sample_rate.max(1));
        let length_ms = samples.len() as f64 * 1000.0 / rate;
        self.stats.blocks += 1;
        self.stats.seconds += length_ms / 1000.0;
        if let Some((arrived, pts, length)) = self.before {
            let wait = at_us.saturating_sub(arrived) as f64 / 1000.0;
            self.stats.late_blocks += u64::from(wait > 2.0 * length);
            self.arrivals.push(wait);
            // The time stamps are whole milliseconds: 2 ms of rounding.
            let off = (pts_ms - pts) as f64 - length;
            self.stats.time_gaps += u64::from(off.abs() > 2.0);
        }
        self.before = Some((at_us, pts_ms, length_ms));

        let peak = samples
            .iter()
            .fold(0.0f64, |p, &x| p.max(f64::from(x).abs()));
        let power: f64 = samples.iter().map(|&x| f64::from(x).powi(2)).sum();
        let rms = (power / samples.len().max(1) as f64).sqrt();
        self.stats.peak = self.stats.peak.max(peak);
        let silent = rms < SILENCE_RMS;
        self.stats.silent_blocks += u64::from(silent);
        if let Some(sine) = &mut self.sine {
            if silent {
                sine.end_run();
            } else {
                sine.push(samples, self.frames, peak);
            }
        }
        self.frames += samples.len() as u64;
        let room = KEEP_SECONDS * self.stats.sample_rate as usize;
        let take = samples.len().min(room.saturating_sub(self.kept.len()));
        self.kept.extend_from_slice(&samples[..take]);
    }

    pub fn kept(&self) -> &[f32] {
        &self.kept
    }

    pub fn sample_rate(&self) -> u32 {
        self.stats.sample_rate
    }

    pub fn finish(mut self) -> SoundStats {
        self.stats.arrival_ms = spread(self.arrivals);
        let rate = f64::from(self.stats.sample_rate);
        self.stats.tone = self.sine.map(|mut sine| {
            sine.end_run();
            if sine.done.1 > 0.0 {
                sine.stats.measured_hz = sine.done.0 * rate / sine.done.1;
            }
            sine.stats
        });
        self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, from: usize, n: usize) -> Vec<f32> {
        (from..from + n)
            .map(|i| (0.5 * (std::f64::consts::TAU * hz * i as f64 / 48_000.0).sin()) as f32)
            .collect()
    }

    /// Blocks of 480 samples (10 ms), on time.
    fn run(samples: &[f32]) -> SoundStats {
        let mut m = SoundMeter::new(Some(1000.0));
        m.start(48_000, 2);
        for (i, b) in samples.chunks(480).enumerate() {
            m.block(i as u64 * 10_000, i as i64 * 10, b);
        }
        m.finish()
    }

    #[test]
    fn a_whole_sine_has_its_frequency_and_no_break() {
        let s = run(&sine(1000.0, 0, 48_000));
        assert_eq!((s.blocks, s.time_gaps, s.late_blocks), (100, 0, 0));
        assert_eq!(s.silent_blocks, 0);
        assert!((s.seconds - 1.0).abs() < 1e-9);
        assert!((s.peak - 0.5).abs() < 0.01);
        let t = s.tone.unwrap();
        assert!((t.measured_hz - 1000.0).abs() < 0.01, "{}", t.measured_hz);
        assert_eq!((t.breaks, t.dropouts), (0, 0));
    }

    #[test]
    fn another_frequency_is_measured_as_it_is() {
        let t = run(&sine(990.0, 0, 48_000)).tone.unwrap();
        assert!((t.measured_hz - 990.0).abs() < 0.1, "{}", t.measured_hz);
    }

    #[test]
    fn noise_around_zero_before_the_sine_is_no_cycle() {
        let mut x: Vec<f32> = (0..450)
            .map(|i| if i % 2 == 0 { 1e-6 } else { -1e-6 })
            .collect();
        x.extend(sine(1000.0, 0, 48_000));
        let t = run(&x).tone.unwrap();
        assert!((t.measured_hz - 1000.0).abs() < 0.01, "{}", t.measured_hz);
    }

    #[test]
    fn a_start_that_rings_across_two_blocks_is_no_break() {
        let mut x = vec![0.0; 470];
        x.extend((0..14).map(|i| if i % 2 == 0 { 0.01 } else { -0.01 }));
        x.extend(sine(1000.0, 12, 48_000)); // begins at its peak
        let t = run(&x).tone.unwrap();
        assert_eq!(t.breaks, 0, "{:?}", t.break_at_s);
    }

    #[test]
    fn lost_samples_are_one_break_each() {
        let mut x = sine(1000.0, 0, 9_600);
        x.extend(sine(1000.0, 9_612, 9_600)); // 12 lost, a quarter period
        x.extend(sine(1000.0, 19_236, 9_600)); // 24 lost
        let t = run(&x).tone.unwrap();
        assert_eq!(t.breaks, 2);
        assert_eq!(t.break_at_s, [0.2, 0.4]);
    }

    #[test]
    fn silence_in_between_is_a_dropout_and_not_a_break() {
        let mut x = vec![0.0; 960];
        x.extend(sine(1000.0, 0, 9_600));
        x.extend(vec![0.0; 960]);
        x.extend(sine(1000.0, 0, 9_600));
        let s = run(&x);
        assert_eq!(s.silent_blocks, 4);
        let t = s.tone.unwrap();
        assert_eq!((t.breaks, t.dropouts), (0, 1));
        assert!((t.measured_hz - 1000.0).abs() < 0.5, "{}", t.measured_hz);
    }

    #[test]
    fn a_hole_in_the_time_stamps_and_a_late_block_are_counted() {
        let mut m = SoundMeter::new(None);
        m.start(48_000, 2);
        let b = [0.1; 480];
        m.block(0, 0, &b);
        m.block(20_000, 10, &b); // exactly two lengths: not late
        m.block(41_000, 20, &b); // late
        m.block(50_000, 40, &b); // 10 ms missing
        let s = m.finish();
        assert_eq!((s.late_blocks, s.time_gaps), (1, 1));
        assert_eq!(s.tone, None);
    }

    #[test]
    fn a_new_stream_is_no_gap() {
        let mut m = SoundMeter::new(Some(1000.0));
        m.start(48_000, 2);
        m.block(0, 0, &sine(1000.0, 0, 480));
        m.start(48_000, 2);
        m.block(9_000_000, 9_000, &sine(1000.0, 0, 480));
        let s = m.finish();
        assert_eq!((s.streams, s.time_gaps, s.late_blocks), (2, 0, 0));
        assert_eq!(s.tone.unwrap().dropouts, 1);
    }

    #[test]
    fn nothing_heard_is_all_zero() {
        assert_eq!(SoundMeter::new(None).finish(), SoundStats::default());
    }
}
