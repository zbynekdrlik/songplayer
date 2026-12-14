//! #360: the share's sound through the network it will meet: a notebook
//! clock off by up to ±300 ppm, chunks delayed by a jittering TCP path (in
//! order), stalls. The stage must keep every boundary filled with the
//! continuous signal — zero underruns, zero skips, no step in the waveform —
//! and hold the depth near its target; a stall longer than the buffer is ONE
//! underrun that grows the target past it.

use super::{AudioStage, BASE_TARGET_S, MAX_TARGET_S, SharePath, StageState};
use crate::screen_share::playout::Playout;

const SLOT_S: f64 = 1.0 / 30.0;
const CHUNK: usize = 480;
const TONE_HZ: f64 = 440.0;
const AMP: f64 = 0.5;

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

struct Net {
    ppm: f64,
    jitter_s: f64,
    /// `(start, length)` of each stall, s on the program clock.
    stalls: Vec<(f64, f64)>,
}

struct Outcome {
    underruns: u64,
    skips: u64,
    /// The largest step between two consecutive output samples once
    /// playing (a gap or a skip shows as a step far over the tone's own).
    max_step: f64,
    /// The lowest and highest depth after the first 10 s, outside a stall
    /// (and the second after it).
    depth_range_s: (f64, f64),
    target_s: f64,
    locked: bool,
    /// The notebook's rate as the fit reads it, ppm.
    rate_ppm: f64,
}

/// Run `seconds` of program boundaries over `net`, a share on the LAN.
fn run(net: &Net, seconds: f64, seed: u64) -> Outcome {
    run_on(net, seconds, seed, SharePath::Lan)
}

/// Run `seconds` of program boundaries over `net`, a share that came by `path`.
fn run_on(net: &Net, seconds: f64, seed: u64, path: SharePath) -> Outcome {
    let rate = 48_000.0;
    let mut rng = Lcg(seed);
    let mut stage = AudioStage::new();
    stage.start_on(48_000, 0, path).unwrap();
    let mut p = Playout::new(48_000);
    // The notebook's frame k is captured at k / (rate · (1 + ppm)) s.
    let nb_rate = rate * (1.0 + net.ppm * 1e-6);
    let mut next_chunk = 0u64;
    let mut last_arrival = 0.0f64;
    let mut pending: Option<(f64, u64)> = None;
    let mut chunk = vec![0.0f32; CHUNK * 2];
    let mut max_step = 0.0f64;
    let mut prev: Option<f32> = None;
    let mut depth_range_s = (f64::MAX, f64::MIN);
    let steps = (seconds / SLOT_S) as u64;
    for b in 0..steps {
        let now = b as f64 * SLOT_S;
        // Every chunk that has arrived by now, in order.
        loop {
            let (arrival, k) = match pending.take() {
                Some(x) => x,
                None => {
                    let k = next_chunk;
                    next_chunk += 1;
                    let captured = (k as f64 * CHUNK as f64) / nb_rate;
                    let mut at = captured + 0.05 + rng.unit() * net.jitter_s;
                    for &(start, len) in &net.stalls {
                        if at >= start && at < start + len {
                            at = start + len;
                        }
                    }
                    at = at.max(last_arrival);
                    last_arrival = at;
                    (at, k)
                }
            };
            if arrival > now {
                pending = Some((arrival, k));
                break;
            }
            for (i, f) in chunk.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let n = k * CHUNK as u64 + i as u64;
                let v = (AMP * (2.0 * std::f64::consts::PI * TONE_HZ * n as f64 / nb_rate).sin())
                    as f32;
                *f = [v, v];
            }
            let ts_us = ((k as f64 * CHUNK as f64) / nb_rate * 1e6) as i64;
            p.push(ts_us, &chunk);
        }
        let depth = p.depth_s();
        let in_stall = net
            .stalls
            .iter()
            .any(|&(start, len)| now >= start && now < start + len + 1.0);
        if now >= 10.0 && !in_stall {
            depth_range_s = (depth_range_s.0.min(depth), depth_range_s.1.max(depth));
        }
        // The stage's clock is the program's: seconds since 1970.
        let out = stage.step(1.79e9 + now, &mut p);
        let playing = out.ts_us.is_some();
        for f in out.samples.as_chunks::<2>().0 {
            if playing && let Some(q) = prev {
                let d = f64::from((f[0] - q).abs());
                max_step = max_step.max(d);
            }
            prev = Some(f[0]);
        }
        if !playing {
            prev = None;
        }
    }
    let status = stage.status();
    Outcome {
        underruns: status.underruns,
        skips: status.skips,
        max_step,
        depth_range_s,
        target_s: stage.target_s(),
        locked: status.locked,
        rate_ppm: status.rate_ppm,
    }
}

/// The tone's own largest step between two samples (at the notebook's
/// fastest rate), with room for the resampler's ripple.
fn tone_step_bound() -> f64 {
    AMP * 2.0 * std::f64::consts::PI * TONE_HZ / 48_000.0 * 1.05
}

/// One drift through the jitter and a short stall.
fn drift_plays_with_no_gap(ppm: f64, seed: u64) {
    {
        let net = Net {
            ppm,
            jitter_s: 0.15,
            stalls: vec![(40.0, 0.3)],
        };
        let o = run(&net, 160.0, seed);
        assert_eq!(o.underruns, 0, "{ppm} ppm");
        assert_eq!(o.skips, 0, "{ppm} ppm");
        assert!(
            o.max_step <= tone_step_bound(),
            "{ppm} ppm: a step of {} in the tone",
            o.max_step
        );
        // The depth swings with the network's jitter (150 ms), never far
        // from the target, whatever the drift.
        let (lo, hi) = o.depth_range_s;
        assert!(
            lo > BASE_TARGET_S - 0.2 && hi < BASE_TARGET_S + 0.2,
            "{ppm} ppm: depth {lo}..{hi} s"
        );
        assert!(o.locked, "{ppm} ppm: the rate fit locked");
        // The notebook is the producer: a slow one (−300) asks for MORE
        // output per input, a fast one less. The fit reads arrivals in 10 ms
        // chunks through the jitter, so it is coarse (its re-bases on the
        // envelope's steps); the level loop holds the depth regardless.
        assert!(
            (o.rate_ppm + ppm).abs() < 120.0,
            "{ppm} ppm: the fit reads {}",
            o.rate_ppm
        );
    }
}

#[test]
fn a_slow_notebook_300_ppm_plays_with_no_gap() {
    drift_plays_with_no_gap(-300.0, 11);
}

#[test]
fn a_fast_notebook_300_ppm_plays_with_no_gap() {
    drift_plays_with_no_gap(300.0, 7);
}

#[test]
fn a_notebook_on_our_clock_plays_with_no_gap() {
    drift_plays_with_no_gap(0.0, 13);
}

#[test]
fn a_stall_longer_than_the_buffer_is_one_underrun_that_grows_the_target() {
    let net = Net {
        ppm: 120.0,
        jitter_s: 0.05,
        stalls: vec![(20.0, 1.2), (60.0, 1.0)],
    };
    let o = run(&net, 90.0, 3);
    assert_eq!(o.underruns, 1, "the second stall fits the grown buffer");
    assert_eq!(o.skips, 0);
    assert!(o.target_s > BASE_TARGET_S + 0.7, "target {}", o.target_s);
    assert!(o.target_s <= MAX_TARGET_S);
    assert!(
        o.max_step <= ramp_step_bound(),
        "the fades carry no jump: {}",
        o.max_step
    );
}

/// #360 (live 11.12.2026: 400 → 500 ms, then a gap at 15:12:27Z): a stall
/// of the same length as the one that grew the target must not gap again.
/// The target grown only by the gap equals the stall exactly, so the second
/// one drained the buffer to nothing and the jitter on top gapped it.
#[test]
fn a_second_stall_as_long_as_the_first_is_covered_by_the_grown_buffer() {
    let net = Net {
        ppm: 0.0,
        jitter_s: 0.05,
        stalls: vec![(20.0, 0.5), (60.0, 0.5)],
    };
    let o = run(&net, 90.0, 17);
    assert_eq!(
        (o.underruns, o.skips),
        (1, 0),
        "only the first stall gaps (target {} s)",
        o.target_s
    );
    assert!(
        o.target_s >= 0.7,
        "the target covers the stall with headroom: {}",
        o.target_s
    );
    assert!(o.max_step <= ramp_step_bound(), "{}", o.max_step);
}

/// #360 (live 14.12.2026, the public path `sp.newlevel.media`): a share that
/// came through the Cloudflare tunnel met stalls of about 0.6 and 0.9 s in its
/// first minute and gapped three times at the LAN's 400 ms target (400 → 850
/// → 1375 ms). A tunnel session starts at the deepest target, so such stalls
/// play through.
fn tunnel_stalls() -> Net {
    Net {
        ppm: 60.0,
        jitter_s: 0.05,
        stalls: vec![(20.0, 0.6), (50.0, 0.95), (80.0, 1.2)],
    }
}

#[test]
fn a_share_through_the_tunnel_plays_its_stalls_through() {
    let o = run_on(&tunnel_stalls(), 100.0, 23, SharePath::Tunnel);
    assert_eq!(
        (o.underruns, o.skips),
        (0, 0),
        "no gap through the tunnel's stalls (target {} s)",
        o.target_s
    );
    assert_eq!(o.target_s, MAX_TARGET_S);
    assert!(o.max_step <= tone_step_bound(), "no step: {}", o.max_step);
}

/// The same stalls gap a share that starts at the LAN's target: why a
/// tunnel session starts deeper.
#[test]
fn the_tunnels_stalls_gap_a_share_at_the_lan_target() {
    let o = run_on(&tunnel_stalls(), 100.0, 23, SharePath::Lan);
    assert!(o.underruns >= 1, "the LAN target gaps: {}", o.underruns);
}

#[test]
fn a_stage_that_never_gets_enough_stays_buffering() {
    let mut stage = AudioStage::new();
    stage.start(48_000, 0).unwrap();
    let mut p = Playout::new(48_000);
    p.push(0, &vec![0.1; 2 * 4_800]);
    for b in 0..100 {
        stage.step(f64::from(b) * SLOT_S, &mut p);
    }
    assert_eq!(stage.state(), StageState::Buffering);
    assert_eq!(p.frames(), 4_800);
}

/// Every resume after an underrun, and the last-resort skip, must come back
/// as a ramp up to the tone: the first block carries the tone's level at its
/// end, and no two samples are further apart than the tone's own.
fn resume_and_skip_ramp_in(rate: u32, ppm: f64, at_s: f64) {
    let case = format!("{rate} Hz, {ppm} ppm, at {at_s} s");
    let stall = tone_blocks(rate, ppm, at_s, Event::Stall);
    assert_eq!(stall.0.underruns, 1, "{case}");
    check_ramps(&stall.1, &format!("stall, {case}"));
    let burst = tone_blocks(rate, ppm, at_s, Event::Burst);
    assert_eq!(burst.0.skips, 1, "{case}");
    check_ramps(&burst.1, &format!("skip, {case}"));
}

/// Early in a session (5 s): both rates, on our clock, slow and fast.
#[test]
fn each_resume_and_skip_early_ramps_in_to_the_full_level_with_no_jump() {
    for rate in [44_100u32, 48_000] {
        for ppm in [0.0, -50.0, 200.0] {
            resume_and_skip_ramp_in(rate, ppm, 5.0);
        }
    }
}

/// Late (31 s, the servo running): one notebook slow and one fast, one per
/// rate (a run is 34 s of blocks, so not every pair of the early test).
#[test]
fn each_resume_and_skip_late_ramps_in_to_the_full_level_with_no_jump() {
    resume_and_skip_ramp_in(44_100, -50.0, 31.0);
    resume_and_skip_ramp_in(48_000, 200.0, 31.0);
}

/// The tone's step plus the 5 ms fade's own slope, with room for the filter.
fn ramp_step_bound() -> f64 {
    (AMP * 2.0 * std::f64::consts::PI * TONE_HZ / 44_100.0 + AMP / super::FADE_FRAMES as f64) * 1.1
}

#[derive(Clone, Copy, PartialEq)]
enum Event {
    /// Nothing comes for 1 s, then all of it.
    Stall,
    /// 1.6 s of sound comes at once on top.
    Burst,
}

/// A 440 Hz tone through one event at `at_s`: the blocks from 1 s before it
/// to 3 s after.
fn tone_blocks(
    rate: u32,
    ppm: f64,
    at_s: f64,
    event: Event,
) -> (super::StageStatus, Vec<Vec<f32>>) {
    let mut stage = AudioStage::new();
    stage.start(rate, 0).unwrap();
    let mut p = Playout::new(rate);
    let nb_rate = f64::from(rate) * (1.0 + ppm * 1e-6);
    let mut sent = 0u64;
    let mut blocks = Vec::new();
    for b in 0..((at_s + 3.0) / SLOT_S) as u64 {
        let now = b as f64 * SLOT_S;
        let stalled = event == Event::Stall && now >= at_s && now < at_s + 1.0;
        let ahead = if event == Event::Burst && now >= at_s {
            1.6
        } else {
            0.0
        };
        let due = ((now + ahead) * nb_rate) as u64;
        if !stalled && due > sent {
            let pcm: Vec<f32> = (sent..due)
                .flat_map(|n| {
                    let x = 2.0 * std::f64::consts::PI * TONE_HZ * n as f64 / nb_rate;
                    [(AMP * x.sin()) as f32; 2]
                })
                .collect();
            p.push((sent as f64 / nb_rate * 1e6) as i64, &pcm);
            sent = due;
        }
        let out = stage.step(now, &mut p).samples.to_vec();
        if now >= at_s - 1.0 {
            blocks.push(out);
        }
    }
    (stage.status(), blocks)
}

fn check_ramps(blocks: &[Vec<f32>], case: &str) {
    let left: Vec<f64> = blocks
        .iter()
        .flat_map(|b| b.as_chunks::<2>().0.iter().map(|f| f64::from(f[0])))
        .collect();
    let step = left
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f64::max);
    assert!(step <= ramp_step_bound(), "{case}: a step of {step}");
    let peak = |b: &[f32]| b[2_400..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let silent = |b: &&Vec<f32>| b.iter().all(|&x| x == 0.0);
    let gap = blocks.iter().rposition(|b| silent(&b));
    if let Some(first) = gap.and_then(|g| blocks.get(g + 1)) {
        assert!(
            peak(first) > 0.45,
            "{case}: the first block peaks at {}",
            peak(first)
        );
    }
}

/// A grown buffer is there to be used: a stall it covers is no gap, even one
/// over a second, which leaves the depth far under the target.
#[test]
fn a_grown_buffer_covers_a_stall_of_over_a_second() {
    let net = Net {
        ppm: 0.0,
        jitter_s: 0.02,
        stalls: vec![(10.0, 1.6), (40.0, 1.3)],
    };
    let o = run(&net, 60.0, 5);
    assert_eq!(o.target_s, MAX_TARGET_S);
    assert_eq!((o.underruns, o.skips), (1, 0), "only the first stall");
    assert!(o.max_step <= ramp_step_bound(), "{}", o.max_step);
}

/// #360 review, finding 8: a full buffer drops its oldest sound with no fade
/// of its own. It carries no click: the buffer is then 4 s deep, over every
/// last-resort limit (the target, at most 1.5 s, + 1 s), so the very next
/// block is a skip, which fades the block before it out and itself in. Bursts
/// under and over the full buffer, over the phases of the servo's window
/// (1 s, 30 blocks): each size every third block from 45 on, the sizes one
/// block apart, so together they land on all 30 phases.
#[test]
fn a_burst_that_overflows_the_buffer_carries_no_jump() {
    for (shift, burst_s) in [3.5, 5.0, 12.0].into_iter().enumerate() {
        for at in (45 + shift as u32..75 + shift as u32).step_by(3) {
            let what = format!("{burst_s} s at block {at}");
            let mut stage = AudioStage::new();
            stage.start(48_000, 0).unwrap();
            let mut p = Playout::new(48_000);
            let mut sent = 0;
            let mut push = |p: &mut Playout, frames: u64| {
                let tone: Vec<f32> = (sent..sent + frames)
                    .flat_map(|n| {
                        let x = 2.0 * std::f64::consts::PI * TONE_HZ * n as f64 / 48_000.0;
                        [(AMP * x.sin()) as f32; 2]
                    })
                    .collect();
                sent += frames;
                p.push(0, &tone);
            };
            push(&mut p, 17_600);
            let mut blocks = Vec::new();
            for b in 0..100u32 {
                let burst = (burst_s * 48_000.0) as u64;
                push(&mut p, if b == at { burst } else { 1_600 });
                let now_s = f64::from(b) * SLOT_S;
                blocks.push(stage.step(now_s, &mut p).samples.to_vec());
            }
            assert_eq!(stage.status().skips, 1, "{what}");
            assert_eq!(p.overflow_frames() > 0, burst_s > 4.0, "{what}");
            check_ramps(&blocks, &what);
        }
    }
}
