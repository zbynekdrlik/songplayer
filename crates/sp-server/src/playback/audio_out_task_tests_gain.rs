//! #403: a gain change keeps the output running (its level ramps in the
//! fan-out, never a rebuild); a pass reads `program_ndi_gain_db` live.

use super::super::*;
use super::{FIXED, entry, no_thread, ran, settings, vban};
use crate::playback::audio_out_block::ProgramBlock;
use sp_core::output_gain::SETTING_PROGRAM_NDI_GAIN_DB;
use std::collections::HashMap;
use std::sync::Arc;

#[test]
fn a_new_gain_keeps_the_output_and_any_other_change_does_not() {
    let a = entry("out-1", FIXED);
    let mut louder = a.clone();
    louder.gain_db = -20.0;
    assert!(same_but_name_or_gain(&a, &louder));
    let mut both = louder.clone();
    both.name = "FOH".into();
    assert!(same_but_name_or_gain(&a, &both));
    let mut moved = louder.clone();
    moved.delay_ms = 100.0;
    assert!(!same_but_name_or_gain(&a, &moved));
    assert_eq!(
        plan(&[ran(&a, 48_000)], &[louder], 48_000),
        Plan {
            steps: vec![Step::Keep(0)],
            stop: vec![]
        }
    );
}

#[tokio::test]
async fn a_gain_change_keeps_the_running_output_and_its_queue() {
    let outputs = AudioOutputs::new();
    let mut resolved = HashMap::new();
    let a = entry("out-1", FIXED);
    apply(
        &outputs,
        settings(vec![a.clone()], 48_000),
        &mut resolved,
        &no_thread,
    )
    .await;
    let foh = vban(&outputs.running()[0]);
    foh.push(ProgramBlock::silence(1));
    let mut quieter = a;
    quieter.gain_db = -20.0;
    apply(
        &outputs,
        settings(vec![quieter], 48_000),
        &mut resolved,
        &no_thread,
    )
    .await;
    assert!(Arc::ptr_eq(&foh, &vban(&outputs.running()[0])));
    assert_eq!(foh.queued(), 1, "its queue kept");
    assert_eq!(outputs.status()[0].gain_db, -20.0);
}

#[tokio::test]
async fn a_pass_reads_the_ndi_gain_from_the_settings() {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    let outputs = AudioOutputs::new();
    let mut state = TaskState::default();
    tick(&pool, &outputs, &mut state, &no_thread).await;
    assert_eq!(outputs.ndi_gain_db(), 0.0, "unset = 0 dB");
    for (stored, db) in [("-20", -20.0), ("junk", 0.0), ("6.5", 6.5), ("", 0.0)] {
        crate::db::models::set_setting(&pool, SETTING_PROGRAM_NDI_GAIN_DB, stored)
            .await
            .unwrap();
        tick(&pool, &outputs, &mut state, &no_thread).await;
        assert_eq!(outputs.ndi_gain_db(), db, "{stored:?}");
    }
}
