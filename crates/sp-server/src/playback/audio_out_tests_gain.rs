//! #403: the fan-out hands each output the block at its OWN gain, after the
//! program's limiter; NDI's audio has a gain of its own; the status shows
//! both.

use std::sync::Arc;
use std::time::Duration;

use sp_ndi::AudioFrame;

use super::tests::{entry, running_vban};
use super::{AudioOutputs, RunningOutput};
use crate::playback::audio_out_block::ProgramBlock;
use crate::playback::vban_out::{VbanOut, VbanTake};

fn flat(level: f32) -> ProgramBlock {
    ProgramBlock {
        due_100ns: 3,
        samples: Some(vec![level; 3200].into()),
        substituted: false,
    }
}

fn take(out: &VbanOut) -> ProgramBlock {
    match out.take_timeout(Duration::ZERO) {
        VbanTake::Block(b) => b,
        other => panic!("no block: {other:?}"),
    }
}

fn first(b: &ProgramBlock) -> f32 {
    b.samples.as_deref().unwrap()[0]
}

fn at_gain(id: &str, out: Arc<VbanOut>, gain_db: f64) -> RunningOutput {
    let mut running = running_vban(id, out);
    running.entry.gain_db = gain_db;
    running
}

#[test]
fn each_output_takes_the_block_at_its_own_gain() {
    let (a, b) = (Arc::new(VbanOut::new()), Arc::new(VbanOut::new()));
    let outputs = AudioOutputs::new();
    outputs.replace(vec![
        at_gain("out-1", a.clone(), 0.0),
        at_gain("out-2", b.clone(), -20.0),
    ]);
    let block = flat(0.5);
    outputs.offer(&block);
    let (ga, gb) = (take(&a), take(&b));
    assert!(
        Arc::ptr_eq(
            ga.samples.as_ref().unwrap(),
            block.samples.as_ref().unwrap()
        ),
        "0 dB passes the very block"
    );
    assert!(
        gb.samples.as_deref().unwrap().iter().all(|s| *s == 0.05),
        "a new output starts AT its gain, no ramp"
    );
    assert_eq!(gb.due_100ns, 3);
}

#[test]
fn a_gain_changed_on_a_kept_output_ramps_there() {
    let out = Arc::new(VbanOut::new());
    let outputs = AudioOutputs::new();
    outputs.replace(vec![at_gain("out-1", out.clone(), 0.0)]);
    outputs.offer(&flat(0.5));
    take(&out);
    outputs.replace(vec![at_gain("out-1", out.clone(), -20.0)]);
    outputs.offer(&flat(0.5));
    let first_block = take(&out);
    assert_eq!(first(&first_block), 0.5, "the ramp starts at the old gain");
    outputs.offer(&flat(0.5));
    let second = take(&out);
    assert_eq!(second.samples.as_deref().unwrap()[2 * 800], 0.05, "landed");
}

#[test]
fn a_removed_outputs_stage_goes_with_it() {
    let out = Arc::new(VbanOut::new());
    let outputs = AudioOutputs::new();
    outputs.replace(vec![at_gain("out-1", out.clone(), 0.0)]);
    outputs.offer(&flat(0.5));
    take(&out);
    outputs.replace(Vec::new());
    outputs.offer(&flat(0.5));
    // Back under the same id at another gain: a NEW output, at its gain.
    outputs.replace(vec![at_gain("out-1", out.clone(), -20.0)]);
    outputs.offer(&flat(0.5));
    assert_eq!(first(&take(&out)), 0.05);
}

#[test]
fn a_disabled_entry_keeps_no_stage_running_and_gets_nothing() {
    let out = Arc::new(VbanOut::new());
    let outputs = AudioOutputs::new();
    let mut off = entry("out-2");
    off.enabled = false;
    off.gain_db = -20.0;
    outputs.replace(vec![
        RunningOutput {
            entry: off,
            built_rate: 48_000,
            sink: None,
            error: None,
        },
        at_gain("out-1", out.clone(), -6.0),
    ]);
    outputs.offer(&flat(0.5));
    let got = take(&out);
    assert_eq!(first(&got), (0.5_f64 * 10f64.powf(-6.0 / 20.0)) as f32);
}

#[test]
fn the_status_shows_each_outputs_gain() {
    let outputs = AudioOutputs::new();
    outputs.replace(vec![
        at_gain("out-1", Arc::new(VbanOut::new()), -20.5),
        at_gain("out-2", Arc::new(VbanOut::new()), 0.0),
    ]);
    let status = outputs.status();
    assert_eq!(status[0].gain_db, -20.5);
    assert_eq!(status[1].gain_db, 0.0);
    let json = serde_json::to_value(&status[0]).unwrap();
    assert_eq!(json["gain_db"], -20.5);
}

fn ndi_audio(level: f32) -> Vec<AudioFrame> {
    vec![AudioFrame {
        data: vec![level; 3200],
        channels: 2,
        sample_rate: 48_000,
        timecode_100ns: None,
    }]
}

#[test]
fn ndi_audio_takes_its_own_gain_set_live() {
    let outputs = AudioOutputs::new();
    assert_eq!(outputs.ndi_gain_db(), 0.0);
    let mut audio = ndi_audio(0.5);
    outputs.apply_ndi_gain(Some(&mut audio));
    assert!(audio[0].data.iter().all(|s| *s == 0.5), "0 dB: untouched");
    // The outputs task's first read (0 dB) is taken at once; a later change
    // ramps.
    assert!(!outputs.set_ndi_gain_db(0.0), "the first read, at 0 dB");
    assert!(outputs.set_ndi_gain_db(-20.0), "a change");
    assert!(
        !outputs.set_ndi_gain_db(-20.0),
        "the same gain is no change"
    );
    assert_eq!(outputs.ndi_gain_db(), -20.0);
    outputs.apply_ndi_gain(None); // a standby boundary: 1600 frames go by
    let mut audio = ndi_audio(0.5);
    outputs.apply_ndi_gain(Some(&mut audio));
    assert!(audio[0].data[0] < 0.5);
    assert_eq!(audio[0].data[2 * 800], 0.05, "landed 2400 frames on");
}

/// #403 review item 3: the first read of `program_ndi_gain_db` (the
/// outputs task's first pass) sets NDI's gain AT the stored value, with no
/// ramp from 0 dB: a box whose NDI runs at −20 dB never starts at 0 dB.
#[test]
fn the_first_ndi_gain_read_is_taken_at_once_with_no_ramp() {
    let outputs = AudioOutputs::new();
    assert!(outputs.set_ndi_gain_db(-20.0), "a change from 0 dB");
    let mut audio = ndi_audio(0.5);
    outputs.apply_ndi_gain(Some(&mut audio));
    assert!(
        audio[0].data.iter().all(|s| *s == 0.05),
        "at the stored gain from the first sample"
    );
    // A later change ramps from there.
    outputs.set_ndi_gain_db(0.0);
    let mut audio = ndi_audio(0.5);
    outputs.apply_ndi_gain(Some(&mut audio));
    assert_eq!(audio[0].data[0], 0.05);
    let last = audio[0].data[2 * 1599];
    assert!(last > 0.05 && last < 0.5, "{last}");
}

#[test]
fn ndi_gain_leaves_the_outputs_alone() {
    let out = Arc::new(VbanOut::new());
    let outputs = AudioOutputs::new();
    outputs.replace(vec![at_gain("out-1", out.clone(), 0.0)]);
    outputs.set_ndi_gain_db(-20.0);
    let block = flat(0.5);
    outputs.offer(&block);
    assert_eq!(take(&out), block);
}

/// #403 review item 6: the work of an output's own limiter above 0 dB is
/// on its status; an output at or below 0 dB shows none.
#[test]
fn the_status_counts_the_frames_each_outputs_gain_limiter_scaled() {
    let (hot, flat_out) = (Arc::new(VbanOut::new()), Arc::new(VbanOut::new()));
    let outputs = AudioOutputs::new();
    outputs.replace(vec![
        at_gain("out-1", hot.clone(), 12.0),
        at_gain("out-2", flat_out.clone(), 0.0),
    ]);
    assert_eq!(outputs.status()[0].gain_limited_frames, 0, "nothing yet");
    outputs.offer(&flat(0.5)); // 0.5 at +12 dB is 1.99, over the 0.98 ceiling
    outputs.offer(&flat(0.1)); // 0.1 at +12 dB is 0.398, under it
    let status = outputs.status();
    assert_eq!(
        status[0].gain_limited_frames,
        1600 + 1600,
        "the hot block and its tail"
    );
    assert_eq!(status[1].gain_limited_frames, 0);
    let json = serde_json::to_value(&status[0]).unwrap();
    assert_eq!(json["gain_limited_frames"], 3200);
}

#[test]
fn ndi_shows_the_frames_its_gain_limiter_scaled() {
    let outputs = AudioOutputs::new();
    assert_eq!(
        outputs.ndi_gain_limited_frames(),
        0,
        "before the first read"
    );
    outputs.set_ndi_gain_db(12.0);
    let mut audio = ndi_audio(0.5);
    outputs.apply_ndi_gain(Some(&mut audio));
    assert_eq!(outputs.ndi_gain_limited_frames(), 1600);
}
