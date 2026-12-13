//! #360: direct, millisecond pins of the stage's pure parts — the lag
//! filter, the stall gate's floor, one `make` and `start`'s refusal. Each
//! kills its mutants on its own, so a mutant of these lines never waits for
//! the 10-minute rate / sim runs (`.config/nextest.toml` runs this module
//! first). Every value is a binary fraction: the pins are exact.

use super::{AudioStage, BASE_TARGET_S, LagFilter, StageState};
use crate::screen_share::playout::Playout;

/// Warm-up, its edge, then the stall gate at its edge both ways and the
/// mean's update (a quarter of a time constant: k = 0.25).
#[test]
fn the_lag_filter_holds_a_stall_just_over_the_gate_and_takes_a_lag_at_it() {
    let mut f = LagFilter::default();
    assert_eq!(f.smooth(100.0, 2.0, 2.0), None);
    // Half a second short of the warm-up: still none.
    assert_eq!(f.smooth(139.5, 2.0, 2.0), None);
    // Exactly the warm-up after the first lag: the mean.
    assert_eq!(f.smooth(140.0, 2.0, 2.0), Some(2.0));
    // 0.625 s over the envelope: a stall's, the mean holds (the step rule
    // would read 2.125, the mean's update 2.1875).
    assert_eq!(f.smooth(141.0, 2.75, 2.125), Some(2.0));
    // Exactly the gate over the envelope, 0.375 from the mean: taken in,
    // 5 s on = a quarter of the way, 2 + 0.25 · 0.375.
    assert_eq!(f.smooth(146.0, 2.375, 1.875), Some(2.09375));
    assert_eq!(f.last, Some((146.0, 2.09375, 1.875)));
    assert_eq!(f.first_s, Some(100.0));
}

/// A lasting step: the envelope moved with the lag, the mean moves by the
/// envelope's step (2 + (0.5 − 0.25)), never towards the lag.
#[test]
fn a_lasting_step_moves_the_mean_by_the_envelope_s_step() {
    let mut f = LagFilter::default();
    assert_eq!(f.smooth(0.0, 2.0, 0.25), None);
    // Warm, and 1.75 s over the envelope: held at 2, the envelope 0.25.
    assert_eq!(f.smooth(40.0, 2.0, 0.25), Some(2.0));
    // 1.25 s under the mean, 0.25 over the new envelope 0.5.
    assert_eq!(f.smooth(45.0, 0.75, 0.5), Some(2.25));
    assert_eq!(f.last, Some((45.0, 2.25, 0.5)));
}

/// The step rule reads the DIFFERENCE from the mean, below 0 too: a lag
/// 0.75 over a mean of −0.25 is a step (−0.25 + (0.25 − (−0.25))).
#[test]
fn a_step_is_read_from_the_mean_below_zero_too() {
    let mut f = LagFilter::default();
    assert_eq!(f.smooth(0.0, -0.25, -0.25), None);
    assert_eq!(f.smooth(40.0, -0.25, -0.25), Some(-0.25));
    assert_eq!(f.smooth(45.0, 0.5, 0.25), Some(0.25));
}

/// Exactly the gate away from the mean is no step: the mean's update,
/// 2 + 0.25 · 0.5 (a step would read 2.25).
#[test]
fn a_lag_exactly_the_gate_from_the_mean_is_no_step() {
    let mut f = LagFilter::default();
    assert_eq!(f.smooth(0.0, 2.0, 2.0), None);
    assert_eq!(f.smooth(40.0, 2.0, 2.0), Some(2.0));
    assert_eq!(f.smooth(45.0, 2.5, 2.25), Some(2.125));
}

/// The floor is `now − produced / rate`, s, at a rate whose frames are no
/// whole ms (44.1 kHz): 88 641 frames = 2.01 s, at 12.5 s = 10.49.
#[test]
fn the_stall_gate_s_floor_is_now_less_the_sound_produced() {
    let mut s = AudioStage::new();
    s.start(44_100, 0).unwrap();
    let mut p = Playout::new(44_100);
    p.push(0, &vec![0.25f32; 88_641 * 2]);
    assert_eq!(s.floor_s(12.5, &p), 10.49);
    // Later and further behind: the least offset stays.
    assert_eq!(s.floor_s(13.0, &p), 10.49);
}

/// The first block: a backlog over the target dropped (0.1 s), one block's
/// input taken and stamped a converter delay before the play point, no cut,
/// and the lag `now − produced` noted (100 − 0.5).
#[test]
fn the_first_block_drops_the_backlog_and_notes_the_lag() {
    let mut s = AudioStage::new();
    s.start(48_000, 7).unwrap();
    let mut p = Playout::with_epoch(48_000, 7);
    p.push(1_000_000, &vec![0.25f32; 24_000 * 2]);
    let delay = s.conv.as_ref().unwrap().delay_frames() as i64;
    let made = s.make(100.0, &mut p);
    let ts = 1_000_000 + (4_800 - delay) * 1_000_000 / 48_000;
    assert_eq!(made, Some((Some(ts), false)));
    assert_eq!(s.state(), StageState::Playing);
    let need = 24_000 - 4_800 - p.frames() as u64;
    assert!((1_590..=1_610).contains(&need), "one block taken: {need}");
    assert_eq!(p.consumed(), 4_800 + need);
    assert_eq!(s.lag.last, Some((100.0, 99.5, 99.5)));
    assert_eq!(s.taken.len(), 3_200);
}

/// Exactly the target buffered: play starts, nothing is dropped. One frame
/// less: still buffering.
#[test]
fn play_starts_exactly_at_the_target() {
    assert_eq!(BASE_TARGET_S, 0.4);
    let target = 19_200;
    let mut s = AudioStage::new();
    s.start(48_000, 0).unwrap();
    let mut p = Playout::new(48_000);
    p.push(0, &vec![0.25f32; (target - 1) * 2]);
    assert_eq!(s.make(1.0, &mut p), None);
    assert_eq!(s.state(), StageState::Buffering);
    p.push(399_980, &[0.25f32; 2]);
    assert!(s.make(1.0, &mut p).is_some());
    assert_eq!(s.state(), StageState::Playing);
    let taken = p.consumed();
    assert!(
        (1_590..=1_610).contains(&taken),
        "one block, nothing dropped: {taken}"
    );
}

/// A buffer of another epoch is no sound of this stage.
#[test]
fn a_buffer_of_another_epoch_makes_nothing() {
    let mut s = AudioStage::new();
    s.start(48_000, 1).unwrap();
    let mut p = Playout::with_epoch(48_000, 2);
    p.push(0, &vec![0.25f32; 24_000 * 2]);
    assert_eq!(s.make(1.0, &mut p), None);
    assert_eq!(p.frames(), 24_000);
}

/// A rate the converter refuses: `Err`, and the stage stays idle.
#[test]
fn a_refused_rate_is_an_error_and_the_stage_stays_idle() {
    let mut s = AudioStage::new();
    assert!(s.start(0, 3).is_err());
    assert_eq!(s.state(), StageState::Idle);
    assert!(s.conv.is_none());
    assert_eq!(s.epoch, 0);
}
