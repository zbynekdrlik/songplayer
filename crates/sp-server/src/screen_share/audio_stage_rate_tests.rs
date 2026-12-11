//! #360: the notebook's rate as the stage reads it, through the delivery a
//! real share meets (owner's share, 11.12.2026: the notebook ran −27..−69
//! ppm against the program clock while the stage read −1500 ppm and held its
//! converter at −300 ppm). Measured at 20 Hz: the raw lag saws by ±35 ms and
//! nothing comes now and then (0.26 and 0.5 s gaps in 78 s; longer ones
//! behind the session's underruns).
//!
//! The arrival model is a WORST case, not the wire: here the sound waits for
//! the next picture (8–27 fps), a saw up to 125 ms, while the page sends it
//! between the pictures' 8 kB pieces (`sp-ui/screen_share.js` `VideoOutbox`).
//!
//! The read rate must be the notebook's within a few ppm, the converter
//! off its clamp, the depth at its target, and no gap after the first stall
//! (that one grows the target past it).
//!
//! A run is [`RUN_S`] long and the rate is judged from [`SETTLED_S`] (the fit
//! locks ~110 s in): the code before each fix reads hundreds of ppm off from
//! the fit's lock on (−200..−510 ppm with the stalls, +135..+215 with the
//! lasting step, #360 census), while the fixed code is within 12 ppm from
//! 300 s on and within 5 ppm at its end. One picture rate per case (the
//! edges, 8 and 27 fps, and 10 fps), each case its own test.

use super::{AudioStage, StageStatus};
use crate::playback::vban_packet::{VBAN_BLOCK_FRAMES, VBAN_CHANNELS};
use crate::screen_share::playout::Playout;
use dstack_resample::{Converter, Fixed};
use sp_core::audio_outputs::PROGRAM_RATE;

const SLOT_S: f64 = 1.0 / 30.0;
/// A run's length, s.
const RUN_S: f64 = 450.0;
/// The rate is judged from here on, s.
const SETTLED_S: f64 = 300.0;
/// The page's sound chunk, frames (10 ms).
const CHUNK: usize = 480;
/// The program's clock, s (seconds since 1970, as the input's boundaries).
const EPOCH_S: f64 = 1.797e9;

/// A small deterministic generator (no dependency).
struct Lcg(u64);

impl Lcg {
    fn unit(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// A share: the notebook `ppm` off our clock, its sound sent with the
/// pictures at `fps`, and a delivery stall in the middle of every `every_s`:
/// `first_stall_s` the first (the one that grows the target), `stall_s` each
/// one after it.
#[derive(Clone, Copy)]
struct Share {
    fps: f64,
    ppm: f64,
    first_stall_s: f64,
    stall_s: f64,
    every_s: f64,
    /// A page freeze at [`FREEZE_AT_S`]: this much of the sound captured
    /// from then on never comes (the page fills at most 1 s of a stall), the
    /// rest a second later at once.
    lost_s: f64,
}

/// When a [`Share::lost_s`] freeze starts, s.
const FREEZE_AT_S: f64 = 100.0;

impl Share {
    /// The stall around `t`: its start and length (0: none).
    fn stall_at(self, t: f64) -> (f64, f64) {
        let n = (t / self.every_s).floor();
        let len = if n < 1.0 {
            self.first_stall_s
        } else {
            self.stall_s
        };
        (n * self.every_s + self.every_s / 2.0, len)
    }

    /// The owner's share at `fps`: −69 ppm, a stall of 1.5 s, then one of
    /// 1 s every minute.
    fn owners(fps: f64) -> Self {
        Share {
            fps,
            ppm: -69.0,
            first_stall_s: 1.5,
            stall_s: 1.0,
            every_s: 60.0,
            lost_s: 0.0,
        }
    }

    /// Whether the sound captured at `captured_s` is lost in the freeze.
    fn lost(self, captured_s: f64) -> bool {
        captured_s >= FREEZE_AT_S && captured_s < FREEZE_AT_S + self.lost_s
    }
}

/// What a run read.
struct Run {
    status: StageStatus,
    /// The largest error of the read rate (the mirror of the notebook's
    /// `ppm`) from `settled_s` on.
    rate_err_ppm: f64,
    /// The largest correction from `settled_s` on.
    max_ppm: f64,
    /// The mean depth's distance from the target over the last minute,
    /// outside a stall and the 2 s after it, s.
    depth_err_s: f64,
    /// Underruns from the second stall on.
    later_underruns: u64,
}

/// A started 48 kHz stage whose converter is the same drifting sinc stage
/// with the shortest filter ([`SHORT_TAPS`] instead of 256): the sinc is 90 %
/// of a step's time and these runs are minutes long. The rate read does not
/// depend on the filter: the converter takes its input by the ratio alone,
/// its length only shifts the delay by a constant (the sound here is a
/// constant level; the filter is the sim's, `audio_stage_sim_tests.rs`).
fn short_sinc_stage() -> AudioStage {
    let mut stage = AudioStage::new();
    stage.start(48_000, 0).unwrap();
    let conv = Converter::drifting_with_taps(
        48_000,
        PROGRAM_RATE,
        VBAN_CHANNELS,
        VBAN_BLOCK_FRAMES,
        Fixed::Output,
        SHORT_TAPS,
    )
    .unwrap();
    stage.input = vec![0.0; conv.input_frames_max() * VBAN_CHANNELS];
    stage.output = vec![0.0; conv.output_frames_max() * VBAN_CHANNELS];
    stage.conv = Some(conv);
    stage
}

/// The shortest sinc dstack builds (its length step).
const SHORT_TAPS: usize = dstack_resample::TAPS_STEP;

/// Arrival of chunk `k` (in order, at or after `last`).
fn arrival(share: Share, k: u64, last: f64, rng: &mut Lcg) -> f64 {
    let nb_rate = 48_000.0 * (1.0 + share.ppm * 1e-6);
    let captured = (k * CHUNK as u64) as f64 / nb_rate;
    // The sound goes out with the next picture, then the network.
    let sent = (captured * share.fps).floor() / share.fps + 1.0 / share.fps;
    let mut at = sent + 0.05 + rng.unit() * 0.03;
    let (start, len) = share.stall_at(at);
    if at >= start && at < start + len {
        at = start + len;
    }
    let freeze_end = FREEZE_AT_S + share.lost_s + 1.0;
    if share.lost_s > 0.0 && at >= FREEZE_AT_S && at < freeze_end {
        at = freeze_end;
    }
    at.max(last)
}

fn in_stall(share: Share, t: f64) -> bool {
    let (start, len) = share.stall_at(t);
    len > 0.0 && t >= start && t < start + len + 2.0
}

fn run(share: Share, seconds: f64, settled_s: f64, seed: u64) -> Run {
    let mut rng = Lcg(seed);
    let mut stage = short_sinc_stage();
    let mut p = Playout::new(48_000);
    let chunk = vec![0.1f32; CHUNK * 2];
    let mut k = 0u64;
    let mut next = arrival(share, 0, 0.0, &mut rng);
    let mut rate_err_ppm = 0.0f64;
    let mut max_ppm = 0.0f64;
    let (mut depth_sum, mut depth_n, mut target) = (0.0f64, 0u32, 0.0f64);
    let mut underruns_at_second_stall = None;
    let second_stall_s = share.every_s * 1.5;
    let steps = (seconds / SLOT_S) as u64;
    for b in 0..steps {
        let now = b as f64 * SLOT_S;
        // Bounded: a slot takes at most its own chunks and a stall's.
        for _ in 0..10_000 {
            if next > now {
                break;
            }
            let captured = (k * CHUNK as u64) as f64 / (48_000.0 * (1.0 + share.ppm * 1e-6));
            if !share.lost(captured) {
                p.push(0, &chunk);
            }
            k += 1;
            next = arrival(share, k, next, &mut rng);
        }
        stage.step(EPOCH_S + now, &mut p);
        let s = stage.status();
        if now >= second_stall_s && underruns_at_second_stall.is_none() {
            underruns_at_second_stall = Some(s.underruns);
        }
        if now >= settled_s {
            rate_err_ppm = rate_err_ppm.max((s.rate_ppm + share.ppm).abs());
            max_ppm = max_ppm.max(s.ppm.abs());
        }
        if now >= seconds - 60.0 && !in_stall(share, now) {
            depth_sum += p.depth_s();
            depth_n += 1;
            target = stage.target_s();
        }
    }
    let depth_err_s = (depth_sum / f64::from(depth_n) - target).abs();
    let status = stage.status();
    Run {
        status,
        rate_err_ppm,
        max_ppm,
        depth_err_s,
        later_underruns: status.underruns - underruns_at_second_stall.unwrap_or(0),
    }
}

fn check(share: Share, seed: u64) {
    let case = format!(
        "{} fps, {} ppm, stalls {} s then {} s every {} s",
        share.fps, share.ppm, share.first_stall_s, share.stall_s, share.every_s
    );
    let r = run(share, RUN_S, SETTLED_S, seed);
    assert!(r.status.locked, "{case}: the fit locked");
    assert!(
        r.rate_err_ppm <= 15.0,
        "{case}: the read rate is {} ppm off the notebook's (at the end {} ppm)",
        r.rate_err_ppm,
        r.status.rate_ppm
    );
    assert!(
        (r.status.rate_ppm + share.ppm).abs() <= 5.0,
        "{case}: at the end the read rate is {} ppm",
        r.status.rate_ppm
    );
    assert!(
        r.max_ppm <= 200.0,
        "{case}: the correction reached {} ppm",
        r.max_ppm
    );
    assert_eq!(r.later_underruns, 0, "{case}: no gap after the first stall");
    assert!(
        r.depth_err_s <= 0.05,
        "{case}: the mean depth {} s off its target",
        r.depth_err_s
    );
}

#[test]
fn a_share_at_8_fps_with_a_stall_a_minute_reads_its_rate() {
    check(Share::owners(8.0), 3);
}

#[test]
fn a_share_at_27_fps_with_a_stall_a_minute_reads_its_rate() {
    check(Share::owners(27.0), 7);
}

/// A fast notebook through the same gaps, at 10 fps: the rate read is the
/// mirror.
#[test]
fn a_fast_notebook_with_stalls_reads_its_rate() {
    let share = Share {
        ppm: 150.0,
        ..Share::owners(10.0)
    };
    check(share, 9);
}

/// No stall: the pictures' bursts alone never moved the read rate (the two
/// picture rates at the edges).
fn no_stall(fps: f64) -> Share {
    Share {
        first_stall_s: 0.0,
        stall_s: 0.0,
        ..Share::owners(fps)
    }
}

#[test]
fn a_share_with_no_stall_at_8_fps_reads_its_rate() {
    check(no_stall(8.0), 11);
}

#[test]
fn a_share_with_no_stall_at_27_fps_reads_its_rate() {
    check(no_stall(27.0), 17);
}

/// A first stall of 2 s (a gap: the target grows to its most), then one of
/// 1.4 s every minute, each covered by the grown buffer.
#[test]
fn long_stalls_the_grown_buffer_covers_never_reach_the_rate() {
    let share = Share {
        first_stall_s: 2.0,
        stall_s: 1.4,
        ..Share::owners(10.0)
    };
    check(share, 19);
}

/// #360 review: a page frozen 3 s fills 1 s, so the lag steps up for good by
/// 2 s. The step is a level, never a slope: the read rate stays the
/// notebook's (one gap, the freeze itself).
fn lasting_step(fps: f64, seed: u64) {
    let share = Share {
        lost_s: 2.0,
        ..no_stall(fps)
    };
    let r = run(share, RUN_S, SETTLED_S, seed);
    let case = format!("{fps} fps");
    assert_eq!(r.status.underruns, 1, "{case}: the freeze is the one gap");
    assert!(
        r.rate_err_ppm <= 15.0 && (r.status.rate_ppm + share.ppm).abs() <= 5.0,
        "{case}: the read rate is {} ppm off (at the end {} ppm)",
        r.rate_err_ppm,
        r.status.rate_ppm
    );
    assert!(
        r.max_ppm <= 200.0,
        "{case}: the correction reached {} ppm",
        r.max_ppm
    );
}

#[test]
fn a_lasting_step_of_the_lag_at_10_fps_is_no_drift() {
    lasting_step(10.0, 23);
}

#[test]
fn a_lasting_step_of_the_lag_at_27_fps_is_no_drift() {
    lasting_step(27.0, 29);
}

/// #360 review: the stalls measured on the owner's share (0.26 and 0.5 s,
/// under the gate, its buffer then ~0.9 s) twice a minute: the mean's small
/// bumps reach no rate. A 0.5 s stall comes after a first one of 1 s (the
/// target grows past it, as on the owner's share).
fn short_stalls(fps: f64, first: f64, stall: f64) -> Share {
    Share {
        first_stall_s: first,
        stall_s: stall,
        every_s: 30.0,
        ..Share::owners(fps)
    }
}

#[test]
fn short_stalls_of_0_3_s_twice_a_minute_at_27_fps_read_the_rate() {
    check(short_stalls(27.0, 0.3, 0.3), 41);
}

#[test]
fn short_stalls_of_0_5_s_twice_a_minute_at_8_fps_read_the_rate() {
    check(short_stalls(8.0, 1.0, 0.5), 37);
}
