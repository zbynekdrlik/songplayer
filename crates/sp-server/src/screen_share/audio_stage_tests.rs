use super::{
    AudioStage, BASE_TARGET_S, FADE_FRAMES, MAX_TARGET_S, SHRINK_AFTER_S, SHRINK_EVERY_S,
    SHRINK_STEP_S, STALL_HEADROOM, StageState, fade,
};
use crate::screen_share::playout::Playout;
use sp_core::screen_share::{STATE_BUFFERING, STATE_IDLE, STATE_PLAYING, STATE_REFILLING};

const SLOT_S: f64 = 1.0 / 30.0;

/// `n` frames of a constant level, interleaved stereo.
fn level(n: usize, v: f32) -> Vec<f32> {
    vec![v; n * 2]
}

/// Push `seconds` of constant 0.5 in 10 ms chunks stamped from `ts0_us`.
fn fill(p: &mut Playout, ts0_us: i64, seconds: f64) {
    let chunks = (seconds * 100.0).round() as i64;
    for k in 0..chunks {
        p.push(ts0_us + k * 10_000, &level(480, 0.5));
    }
}

#[test]
fn the_states_name_their_status_word() {
    assert_eq!(StageState::Idle.as_str(), STATE_IDLE);
    assert_eq!(StageState::Buffering.as_str(), STATE_BUFFERING);
    assert_eq!(StageState::Playing.as_str(), STATE_PLAYING);
    let r = StageState::Refilling {
        since_s: 0.0,
        resumed: false,
    };
    assert_eq!(r.as_str(), STATE_REFILLING);
}

#[test]
fn an_idle_stage_gives_silence_with_no_stamp() {
    let mut s = AudioStage::default();
    let mut p = Playout::new(48_000);
    fill(&mut p, 0, 1.0);
    let out = s.step(0.0, &mut p);
    assert_eq!(out.samples.len(), 3_200);
    assert!(out.samples.iter().all(|&x| x == 0.0));
    assert_eq!(out.ts_us, None);
    assert_eq!(p.frames(), 48_000, "an idle stage takes nothing");
    assert_eq!(s.state(), StageState::Idle);
}

#[test]
fn a_session_buffers_to_the_target_then_plays_after_one_block() {
    let mut s = AudioStage::new();
    s.start(48_000, 0).unwrap();
    assert_eq!(s.state(), StageState::Buffering);
    let mut p = Playout::new(48_000);
    fill(&mut p, 1_000_000, 0.39);
    let out = s.step(0.0, &mut p);
    assert!(out.samples.iter().all(|&x| x == 0.0));
    assert_eq!(s.state(), StageState::Buffering);
    fill(&mut p, 1_390_000, 0.01);
    // At the target: the first block is made and held (silence leaves now).
    let out = s.step(SLOT_S, &mut p);
    assert!(out.samples.iter().all(|&x| x == 0.0));
    assert_eq!(out.ts_us, None);
    assert_eq!(s.state(), StageState::Playing);
    let taken = 19_200 - p.frames();
    assert!((1_590..=1_610).contains(&taken), "one block taken: {taken}");
    // The next boundary: that block leaves, faded in, stamped at the start.
    let out = s.step(2.0 * SLOT_S, &mut p);
    assert_eq!(out.ts_us, Some(1_000_000));
    assert!(out.samples[0].abs() < 1e-6);
    // Past the fade and the converter's start-up delay: the level.
    let tail = &out.samples[3_000..];
    assert!(
        tail.iter().all(|&x| (x - 0.5).abs() < 0.01),
        "{:?}",
        &tail[..4]
    );
    assert_eq!(s.status().underruns, 0);
}

#[test]
fn a_refused_rate_leaves_the_stage_idle() {
    let mut s = AudioStage::new();
    assert!(s.start(0, 0).is_err());
    assert_eq!(s.state(), StageState::Idle);
}

/// Bring a stage to steady play at 48 kHz with `seconds` buffered.
fn playing(seconds: f64) -> (AudioStage, Playout, f64) {
    let mut s = AudioStage::new();
    s.start(48_000, 0).unwrap();
    let mut p = Playout::new(48_000);
    fill(&mut p, 0, seconds);
    let mut t = 10_000.0; // the program clock never starts at 0
    for _ in 0..3 {
        s.step(t, &mut p);
        t += SLOT_S;
    }
    assert_eq!(s.state(), StageState::Playing);
    (s, p, t)
}

#[test]
fn an_underrun_fades_the_held_block_out_and_counts_once() {
    let (mut s, mut p, mut t) = playing(0.5);
    // Drain the buffer with no new data: the underrun comes.
    let mut last = Vec::new();
    let mut steps = 0;
    while s.state() == StageState::Playing {
        last = s.step(t, &mut p).samples.to_vec();
        t += SLOT_S;
        steps += 1;
        assert!(steps < 100);
    }
    assert_eq!(s.status().underruns, 1);
    // The block that left at the underrun faded to 0 at its end.
    let end = last.len() - 2;
    assert_eq!(last[end], 0.0);
    assert!((last[end - 2 * FADE_FRAMES] - 0.5).abs() < 0.01);
    // Silence after it, and still one underrun while nothing comes.
    for _ in 0..10 {
        let out = s.step(t, &mut p);
        assert!(out.samples.iter().all(|&x| x == 0.0));
        assert_eq!(out.ts_us, None);
        t += SLOT_S;
    }
    assert_eq!(s.status().underruns, 1);
    assert!(matches!(
        s.state(),
        StageState::Refilling { resumed: false, .. }
    ));
}

#[test]
fn the_stall_grows_the_target_and_play_resumes_faded_in() {
    let (mut s, mut p, mut t) = playing(0.5);
    while s.state() == StageState::Playing {
        s.step(t, &mut p);
        t += SLOT_S;
    }
    let since = t - SLOT_S;
    // 0.6 s with nothing.
    while t < since + 0.6 {
        s.step(t, &mut p);
        t += SLOT_S;
    }
    fill(&mut p, 10_000_000, 0.05);
    s.step(t, &mut p);
    // #360: the target covers the whole stall (the depth that ran out + the
    // gap) with half of it again as headroom, at most the cap.
    let grow = t - since;
    let want = ((BASE_TARGET_S + grow) * 1.5).min(MAX_TARGET_S);
    assert!(
        (s.target_s() - want).abs() < 1e-9,
        "{} vs {}",
        s.target_s(),
        want
    );
    assert!(matches!(
        s.state(),
        StageState::Refilling { resumed: true, .. }
    ));
    // Refill to the grown target: play again, the first block faded in.
    fill(&mut p, 10_050_000, 1.6);
    t += SLOT_S;
    s.step(t, &mut p);
    assert_eq!(s.state(), StageState::Playing);
    t += SLOT_S;
    let target = s.target_s();
    let out = s.step(t, &mut p);
    // The backlog over the target was dropped inside the gap: play went on
    // from the target (1.65 s buffered, the target at its 1.5 s cap).
    let skipped_us = ((1.65 - target) * 1e6) as i64;
    let ts = out.ts_us.unwrap();
    assert!((ts - (10_000_000 + skipped_us)).abs() < 25_000, "{ts}");
    assert!((p.depth_s() - (target - 2.0 * SLOT_S)).abs() < 0.002);
    assert!(out.samples[0].abs() < 1e-6);
    assert_eq!(s.status().underruns, 1);
}

#[test]
fn a_short_stall_grows_the_target_with_headroom_and_never_past_the_cap() {
    let (mut s, mut p, mut t) = playing(0.5);
    for round in 0..20 {
        while s.state() == StageState::Playing {
            s.step(t, &mut p);
            t += SLOT_S;
        }
        // Data back at the very next boundary: a gap of one slot. #360: the
        // whole stall (the target that ran out + the gap) with half again as
        // headroom, never past the cap.
        let before = s.target_s();
        fill(&mut p, 0, 0.05);
        s.step(t, &mut p);
        t += SLOT_S;
        let want = ((before + SLOT_S) * 1.5).min(MAX_TARGET_S);
        assert!((s.target_s() - want).abs() < 1e-9, "round {round}");
        fill(&mut p, 0, MAX_TARGET_S + 0.1);
        s.step(t, &mut p);
        t += SLOT_S;
        p.skip(usize::MAX);
    }
    assert_eq!(s.target_s(), MAX_TARGET_S);
}

#[test]
fn the_target_shrinks_only_after_ten_clean_minutes_one_step_a_minute() {
    let (mut s, mut p, mut t) = playing(0.5);
    while s.state() == StageState::Playing {
        s.step(t, &mut p);
        t += SLOT_S;
    }
    fill(&mut p, 0, 0.05);
    s.step(t, &mut p);
    let grown = s.target_s();
    assert!(grown >= BASE_TARGET_S * STALL_HEADROOM - 1e-9);
    let underrun_at = t - SLOT_S;
    // Keep the buffer topped up; step at 1 s strides (the shrink reads the
    // clock only).
    let mut seen = Vec::new();
    while t < underrun_at + SHRINK_AFTER_S + 3.0 * SHRINK_EVERY_S + 1.0 {
        if p.frames() < 96_000 {
            fill(&mut p, 0, 2.0);
        }
        s.step(t, &mut p);
        seen.push((t, s.target_s()));
        t += 1.0;
    }
    for &(at, target) in &seen {
        let clean = at - underrun_at;
        let expect = if clean < SHRINK_AFTER_S {
            grown
        } else {
            let steps = 1.0 + ((clean - SHRINK_AFTER_S) / SHRINK_EVERY_S).floor();
            (grown - steps * SHRINK_STEP_S).max(BASE_TARGET_S)
        };
        assert!(
            (target - expect).abs() < 1e-6,
            "at {clean:.1} s clean: {target} vs {expect}"
        );
    }
}

#[test]
fn a_burst_far_over_the_target_is_skipped_under_a_fade() {
    let (mut s, mut p, t) = playing(0.5);
    fill(&mut p, 0, 3.0);
    let out = s.step(t, &mut p).samples.to_vec();
    // The held block fades out before the skip.
    assert_eq!(out[out.len() - 1], 0.0);
    let out = s.step(t + SLOT_S, &mut p);
    // The block after it fades in.
    assert!(out.samples[0].abs() < 1e-6);
    assert_eq!(s.status().skips, 1);
    assert_eq!(s.status().underruns, 0);
    assert!(
        (p.depth_s() - (BASE_TARGET_S - 2.0 * SLOT_S)).abs() < 0.01,
        "skipped down to the target: {}",
        p.depth_s()
    );
}

#[test]
fn a_stop_fades_the_held_block_out_then_gives_silence() {
    let (mut s, mut p, t) = playing(1.0);
    s.stop();
    assert_eq!(s.state(), StageState::Idle);
    let out = s.step(t, &mut p).samples.to_vec();
    assert_eq!(out[out.len() - 1], 0.0);
    assert!((out[3_200 - 2 * FADE_FRAMES - 2] - 0.5).abs() < 0.01);
    let out = s.step(t + SLOT_S, &mut p);
    assert!(out.samples.iter().all(|&x| x == 0.0));
}

#[test]
fn a_restart_keeps_the_counters_and_resets_the_target() {
    let (mut s, mut p, mut t) = playing(0.5);
    while s.state() == StageState::Playing {
        s.step(t, &mut p);
        t += SLOT_S;
    }
    fill(&mut p, 0, 0.05);
    s.step(t, &mut p);
    assert!(s.target_s() > BASE_TARGET_S);
    s.start(44_100, 0).unwrap();
    assert_eq!(s.target_s(), BASE_TARGET_S);
    assert_eq!(s.state(), StageState::Buffering);
    assert_eq!(s.status().underruns, 1);
    assert_eq!(s.status().target_ms, BASE_TARGET_S * 1000.0);
}

#[test]
fn a_fade_ramps_linearly_over_its_frames() {
    let mut b = vec![1.0f32; 3_200];
    fade(&mut b, true, FADE_FRAMES);
    assert_eq!(b[0], 0.0);
    assert_eq!(b[1], 0.0);
    assert_eq!(b[2], 1.0 / FADE_FRAMES as f32);
    assert_eq!(
        b[2 * (FADE_FRAMES - 1)],
        (FADE_FRAMES - 1) as f32 / FADE_FRAMES as f32
    );
    assert_eq!(b[2 * FADE_FRAMES], 1.0);
    let mut b = vec![1.0f32; 3_200];
    fade(&mut b, false, FADE_FRAMES);
    assert_eq!(b[3_199], 0.0);
    assert_eq!(b[3_197], 1.0 / FADE_FRAMES as f32);
    assert_eq!(b[3_200 - 2 * FADE_FRAMES - 1], 1.0);
    let mut short = vec![1.0f32; 8];
    fade(&mut short, true, 99);
    assert_eq!(short, vec![0.0, 0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75]);
}

#[test]
fn the_lag_filter_is_warm_after_two_time_constants_and_follows_a_ramp() {
    use super::{LAG_TAU_S, LAG_WARMUP_S, LagFilter};
    assert_eq!((LAG_TAU_S, LAG_WARMUP_S), (20.0, 40.0));
    // Every step under the stall gate (0.5 s): a mean, never a level step.
    let mut f = LagFilter::default();
    assert_eq!(f.smooth(10.0, 0.2, 0.2), None);
    // A whole time constant later the gain is clamped at 1: the new lag.
    assert_eq!(f.smooth(30.0, 0.6, 0.6), None);
    // A tenth of one: a tenth of the way (0.6 + 0.1 · 0.4).
    assert_eq!(f.smooth(32.0, 1.0, 1.0), None);
    // 40 s after the first lag: warm. 0.9 of the way from 0.64 to 0.64.
    let warm = f.smooth(50.0, 0.64, 0.64).unwrap();
    assert!((warm - 0.64).abs() < 1e-12, "{warm}");
    let next = f.smooth(52.0, 1.04, 1.04).unwrap();
    assert!((next - 0.68).abs() < 1e-12, "{next}");
    // A time that goes back moves nothing, and is before the warm-up.
    assert_eq!(f.smooth(49.0, 1.0, 1.0), None);
    let again = f.smooth(52.0, 0.68, 0.68).unwrap();
    assert!((again - 0.68).abs() < 1e-12, "{again}");
}

/// #360: a lag more than the gate over the arrival envelope is a delivery
/// stall's: the mean holds and its clock moves on, so the next lag weighs
/// one step, not the stall.
#[test]
fn a_lag_over_the_stall_gate_holds_the_mean() {
    use super::{LagFilter, STALL_GATE_S};
    assert_eq!(STALL_GATE_S, 0.5);
    let mut f = LagFilter::default();
    assert_eq!(f.smooth(0.0, 1.0, 1.0), None);
    assert_eq!(f.smooth(40.0, 1.0, 1.0), Some(1.0));
    // 0.6 s over the envelope: held (taken in: 1.0 + 0.05 · 0.6 = 1.03).
    assert_eq!(f.smooth(41.0, 1.6, 1.0), Some(1.0));
    // One second after the held lag, not two: 1.0 + 0.05 · 0.2.
    let next = f.smooth(42.0, 1.2, 1.0).unwrap();
    assert!((next - 1.01).abs() < 1e-12, "{next}");
    // Exactly the gate over it: taken in, 1.01 + 0.05 · (1.5 − 1.01).
    let at_gate = f.smooth(43.0, 1.5, 1.0).unwrap();
    assert!((at_gate - 1.0345).abs() < 1e-12, "{at_gate}");
    // The mean over the envelope (its saw): a lag the gate over the envelope
    // but under it from the mean is a stall's all the same (taken in: 1.22).
    let mut f = LagFilter::default();
    assert_eq!(f.smooth(0.0, 1.2, 1.0), None);
    assert_eq!(f.smooth(40.0, 1.2, 1.0), Some(1.2));
    assert_eq!(f.smooth(41.0, 1.6, 1.0), Some(1.2));
}

/// #360 review: a lag the envelope confirms more than the gate away from the
/// mean is a lasting step (a page frozen past its 1 s fill, a fill not taken
/// back): the mean takes it at once, a level the rate fit re-bases away, never
/// a ramp it reads as drift.
#[test]
fn a_lasting_step_of_the_lag_moves_the_mean_at_once() {
    use super::LagFilter;
    let mut f = LagFilter::default();
    assert_eq!(f.smooth(0.0, 1.0, 1.0), None);
    assert_eq!(f.smooth(40.0, 1.0, 1.0), Some(1.0));
    // Up 1 s, the envelope 0.6 s with it (0.4 s under): the mean moves by
    // the envelope's step (a ramp: 1.05; the lag itself: 2.0).
    assert_eq!(f.smooth(41.0, 2.0, 1.6), Some(1.6));
    // Down 0.6 s, the envelope with it: back by its step.
    assert_eq!(f.smooth(42.0, 1.0, 1.0), Some(1.0));
    // Exactly the gate away: the mean, 1.0 + 0.05 · 0.5.
    let at_gate = f.smooth(43.0, 1.5, 1.5).unwrap();
    assert!((at_gate - 1.025).abs() < 1e-12, "{at_gate}");
}

#[test]
fn a_buffer_of_another_session_is_not_this_stage_s_sound() {
    let (mut s, _, t) = playing(0.5);
    let mut other = Playout::with_epoch(48_000, 9);
    fill(&mut other, 0, 0.5);
    s.step(t, &mut other);
    s.step(t + SLOT_S, &mut other);
    assert_eq!(other.frames(), 24_000, "nothing was taken");
    assert_eq!(s.status().underruns, 0, "and nothing ran out");
    s.start(48_000, 9).unwrap();
    s.step(t + 2.0 * SLOT_S, &mut other);
    assert_eq!(s.state(), StageState::Playing);
}

#[test]
fn a_stopped_stage_forgets_a_grown_target() {
    let (mut s, mut p, mut t) = playing(0.5);
    while s.state() == StageState::Playing {
        s.step(t, &mut p);
        t += SLOT_S;
    }
    fill(&mut p, 0, 0.05);
    s.step(t, &mut p);
    assert!(s.target_s() > BASE_TARGET_S);
    s.stop();
    assert_eq!(s.target_s(), BASE_TARGET_S);
}

/// A fill that finds under 5 ms buffered cannot fade the sound before it:
/// the buffer ran out, so the held block does, and it counts.
#[test]
fn a_fill_into_a_nearly_empty_buffer_is_a_faded_underrun() {
    let (mut s, mut p, t) = playing(0.5);
    let left = p.frames();
    p.skip(left - 100);
    // 1 s: enough to refill any target a one-slot stall grows to.
    p.push_silence(0, 48_000);
    let out = s.step(t, &mut p).samples.to_vec();
    assert_eq!(s.status().underruns, 1);
    assert!((out[0] - 0.5).abs() < 0.01);
    assert_eq!(out[3_199], 0.0);
    // Once: the refill plays on.
    s.step(t + SLOT_S, &mut p);
    s.step(t + 2.0 * SLOT_S, &mut p);
    assert_eq!(s.state(), StageState::Playing);
    assert_eq!(s.status().underruns, 1);
}

#[test]
fn left_and_right_stay_apart() {
    let mut s = AudioStage::new();
    s.start(44_100, 0).unwrap();
    let mut p = Playout::new(44_100);
    let pcm: Vec<f32> = (0..2 * 22_050)
        .map(|i| if i % 2 == 0 { 0.5 } else { -0.25 })
        .collect();
    p.push(0, &pcm);
    for k in 0..4 {
        s.step(f64::from(k) * SLOT_S, &mut p);
    }
    let out = s.step(4.0 * SLOT_S, &mut p);
    for f in out.samples.as_chunks::<2>().0 {
        assert!(
            (f[0] - 0.5).abs() < 0.01 && (f[1] + 0.25).abs() < 0.01,
            "{f:?}"
        );
    }
}

#[test]
fn exactly_one_block_s_worth_still_plays_one_frame_less_is_an_underrun() {
    for (short, underruns) in [(0, 0), (1, 1)] {
        let (mut s, mut p, t) = playing(0.5);
        let need = s.conv.as_ref().unwrap().input_frames_next();
        p.skip(p.frames() - need + short);
        s.step(t, &mut p);
        assert_eq!(s.status().underruns, underruns, "{short} short of {need}");
        assert_eq!(p.frames(), if short == 0 { 0 } else { need - 1 });
    }
}

/// The servo works through the converter's ratio: 0.3 s too much buffered, on
/// equal clocks, is played a little faster (never skipped).
#[test]
fn a_backlog_is_drained_by_the_ratio() {
    let (mut s, mut p, mut t) = playing(0.4);
    fill(&mut p, 0, 0.3);
    let from = p.depth_s();
    let mut lowest = 0.0f64;
    for _ in 0..1_200 {
        fill_frames(&mut p, 1_600);
        s.step(t, &mut p);
        lowest = lowest.min(s.status().ppm);
        t += SLOT_S;
    }
    assert!(lowest < -150.0, "{lowest} ppm");
    let drained_ms = (from - p.depth_s()) * 1000.0;
    // 40 s at up to 200 ppm, 5 ppm/s: 4 ms.
    assert!((2.0..6.0).contains(&drained_ms), "{drained_ms} ms");
    assert_eq!((s.status().skips, s.status().underruns), (0, 0));
}

fn fill_frames(p: &mut Playout, n: usize) {
    p.push(0, &level(n, 0.5));
}

/// #360 review: a tunnel session's target never shrinks under its start
/// (clean for well past the shrink time, on a clock from 0).
#[test]
fn a_tunnel_sessions_target_never_shrinks_under_its_start() {
    use super::SharePath;
    let mut s = AudioStage::new();
    s.start_on(48_000, 0, SharePath::Tunnel).unwrap();
    let mut p = Playout::new(48_000);
    let mut t = 0.0;
    while t < SHRINK_AFTER_S + 5.0 * SHRINK_EVERY_S {
        if p.frames() < 96_000 {
            fill(&mut p, (t * 1e6) as i64, 2.0);
        }
        s.step(t, &mut p);
        assert_eq!(s.target_s(), MAX_TARGET_S, "at {t} s");
        t += 1.0;
    }
}
