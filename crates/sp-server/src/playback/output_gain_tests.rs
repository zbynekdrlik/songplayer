//! #403: one output's gain stage — 0 dB bit-identical, the exact gain, the
//! ramp's first and last frame, a positive gain under the ceiling, the
//! limiter's tail before it passes blocks through again, silence in step.

use std::sync::Arc;

use sp_decoder::LIMIT_CEILING;
use sp_ndi::AudioFrame;

use super::{GAIN_RAMP_FRAMES, GainStage};
use crate::playback::audio_out_block::ProgramBlock;

const FRAMES: usize = 1600;

/// One program block whose every sample is `level`.
fn flat(level: f32) -> ProgramBlock {
    ProgramBlock {
        due_100ns: 7,
        samples: Some(Arc::from(vec![level; FRAMES * 2])),
        substituted: false,
    }
}

fn samples(b: &ProgramBlock) -> &[f32] {
    b.samples.as_deref().expect("samples")
}

/// Left channel of frame `k`.
fn left(b: &ProgramBlock, k: usize) -> f32 {
    samples(b)[2 * k]
}

#[test]
fn the_ramp_lasts_50_ms_at_48_khz() {
    assert_eq!(GAIN_RAMP_FRAMES, 2400);
}

#[test]
fn zero_db_passes_the_very_same_block() {
    let mut stage = GainStage::at(0.0);
    assert!(stage.is_passthrough());
    let block = flat(0.5);
    let out = stage.apply(&block);
    assert!(Arc::ptr_eq(
        block.samples.as_ref().unwrap(),
        out.samples.as_ref().unwrap()
    ));
    assert_eq!(out, block);
    assert_eq!(stage.target_db(), 0.0);
}

#[test]
fn a_negative_gain_scales_every_sample_exactly() {
    let mut stage = GainStage::at(-20.0);
    assert_eq!(stage.target_db(), -20.0);
    assert!(!stage.is_passthrough());
    let block = ProgramBlock {
        due_100ns: 42,
        samples: Some(Arc::from(
            (0..FRAMES * 2)
                .map(|i| (i as f32 / 4000.0) - 0.4)
                .collect::<Vec<_>>(),
        )),
        substituted: false,
    };
    let out = stage.apply(&block);
    assert_eq!(out.due_100ns, 42);
    assert!(!out.substituted);
    for (x, y) in samples(&block).iter().zip(samples(&out)) {
        assert_eq!(*y, (f64::from(*x) * 0.1) as f32);
    }
}

#[test]
fn a_gain_change_ramps_from_the_old_gain_and_lands_exactly() {
    let mut stage = GainStage::at(0.0);
    stage.set_target_db(-20.0);
    let first = stage.apply(&flat(0.5));
    // Frame 0 still plays at the old gain, then every frame lower.
    assert_eq!(left(&first, 0), 0.5);
    assert_eq!(samples(&first)[1], 0.5);
    let step = (0.1 - 1.0) / 2400.0;
    assert!((f64::from(left(&first, 1)) - 0.5 * (1.0 + step)).abs() < 1e-7);
    for k in 1..FRAMES {
        assert!(left(&first, k) < left(&first, k - 1), "frame {k}");
    }
    let second = stage.apply(&flat(0.5));
    // Frame 2399 is the ramp's last step, frame 2400 the target exactly.
    let last = left(&second, 2399 - FRAMES);
    assert!(last > 0.05 && last < 0.0502, "{last}");
    let landed = (0.5_f64 * 0.1) as f32;
    for k in (2400 - FRAMES)..FRAMES {
        assert_eq!(left(&second, k), landed, "frame {}", k + FRAMES);
    }
}

#[test]
fn the_same_gain_asked_again_never_restarts_a_ramp() {
    let mut stage = GainStage::at(0.0);
    stage.set_target_db(-20.0);
    stage.apply(&flat(0.5));
    stage.set_target_db(-20.0);
    let second = stage.apply(&flat(0.5));
    assert_eq!(left(&second, 2400 - FRAMES), (0.5_f64 * 0.1) as f32);
}

#[test]
fn a_change_during_a_ramp_ramps_on_from_where_it_is() {
    let mut stage = GainStage::at(0.0);
    stage.set_target_db(-20.0);
    let first = stage.apply(&flat(0.5));
    stage.set_target_db(0.0);
    let second = stage.apply(&flat(0.5));
    // No jump at the change: the next frame is within one step of the last.
    let gap = (left(&second, 0) - left(&first, FRAMES - 1)).abs();
    assert!(gap < 0.001, "{gap}");
    assert!(left(&second, 1) > left(&second, 0), "now rising");
    // 2400 frames after the change it is back at unity, then passes through.
    let third = stage.apply(&flat(0.5));
    assert_eq!(left(&third, 2400 - FRAMES), 0.5);
    assert!(stage.is_passthrough());
    let block = flat(0.5);
    let fourth = stage.apply(&block);
    assert!(Arc::ptr_eq(
        block.samples.as_ref().unwrap(),
        fourth.samples.as_ref().unwrap()
    ));
}

#[test]
fn a_positive_gain_raises_a_quiet_block_exactly() {
    let mut stage = GainStage::at(12.0);
    let out = stage.apply(&flat(0.1));
    let g = 10f64.powf(12.0 / 20.0);
    for y in samples(&out) {
        assert_eq!(*y, (0.1_f64 * g) as f32);
    }
}

#[test]
fn a_positive_gain_never_leaves_above_the_ceiling() {
    let mut stage = GainStage::at(12.0);
    let loud = ProgramBlock {
        due_100ns: 0,
        samples: Some(Arc::from(
            (0..FRAMES * 2)
                .map(|i| 0.98 * ((i as f32) * 0.01).sin())
                .collect::<Vec<_>>(),
        )),
        substituted: false,
    };
    for _ in 0..5 {
        let out = stage.apply(&loud);
        let peak = samples(&out).iter().fold(0.0_f32, |m, s| m.max(s.abs()));
        assert!(peak <= LIMIT_CEILING, "{peak}");
        assert!(peak > 0.9, "{peak}: the limiter scales, it never mutes");
    }
}

#[test]
fn back_at_0_db_the_stage_waits_for_its_limiters_tail() {
    let mut stage = GainStage::at(12.0);
    stage.apply(&flat(0.98));
    stage.set_target_db(0.0);
    stage.apply(&flat(0.1));
    stage.apply(&flat(0.1));
    // The ramp is over (3200 frames), the limiter's tail is not.
    let block = flat(0.1);
    let tail = stage.apply(&block);
    assert!(!Arc::ptr_eq(
        block.samples.as_ref().unwrap(),
        tail.samples.as_ref().unwrap()
    ));
    assert!(left(&tail, 0) < 0.1, "the tail still holds the gain down");
    assert!(left(&tail, FRAMES - 1) > left(&tail, 0), "and releases");
    let mut passed = None;
    for n in 0..60 {
        if stage.is_passthrough() {
            passed = Some(n);
            break;
        }
        stage.apply(&flat(0.1));
    }
    let n = passed.expect("at rest within 60 blocks");
    assert!(
        n > 10,
        "a 50 ms release takes ~26 blocks to reach unity: {n}"
    );
}

#[test]
fn silence_moves_the_ramp_in_step_with_time_and_stays_silence() {
    let mut stage = GainStage::at(0.0);
    stage.set_target_db(-20.0);
    let silence = ProgramBlock::silence(9);
    assert_eq!(stage.apply(&silence), silence);
    let next = stage.apply(&flat(0.5));
    assert!(left(&next, 0) < 0.5, "1600 frames of the ramp went by");
    assert_eq!(left(&next, 2400 - FRAMES), (0.5_f64 * 0.1) as f32);
}

#[test]
fn silence_lets_the_limiters_tail_decay() {
    let mut stage = GainStage::at(12.0);
    stage.apply(&flat(0.98));
    stage.set_target_db(0.0);
    for _ in 0..40 {
        stage.apply(&ProgramBlock::silence(0));
    }
    assert!(stage.is_passthrough());
}

fn ndi_frame(level: f32) -> AudioFrame {
    AudioFrame {
        data: vec![level; FRAMES * 2],
        channels: 2,
        sample_rate: 48_000,
        timecode_100ns: None,
    }
}

#[test]
fn ndi_frames_take_the_gain_in_place() {
    let mut stage = GainStage::at(-20.0);
    let mut frames = vec![ndi_frame(0.5)];
    stage.apply_frames(Some(&mut frames));
    assert!(frames[0].data.iter().all(|s| *s == (0.5_f64 * 0.1) as f32));
    let mut unity = GainStage::at(0.0);
    let mut kept = vec![ndi_frame(0.5)];
    unity.apply_frames(Some(&mut kept));
    assert!(kept[0].data.iter().all(|s| *s == 0.5));
}

#[test]
fn ndi_standby_moves_the_ramp_one_block() {
    let mut stage = GainStage::at(0.0);
    stage.set_target_db(-20.0);
    stage.apply_frames(None);
    let mut frames = vec![ndi_frame(0.5)];
    stage.apply_frames(Some(&mut frames));
    assert!(frames[0].data[0] < 0.5);
    assert_eq!(frames[0].data[2 * (2400 - FRAMES)], (0.5_f64 * 0.1) as f32);
}
