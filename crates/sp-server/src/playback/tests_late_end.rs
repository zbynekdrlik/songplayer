//! #385: a song's late end after a tap. The operator taps song B while song
//! A plays; A's `Ended` reaches the engine after the tap's Play went out and
//! before B's `Started`. That end is A's: it never selects a next song over
//! the tap (Continuous), never stops the tap (Single), never restarts it
//! (Loop). A song's own end, with no Play in between, still advances. A
//! child of `tests_trim.rs`, reusing its rig.

use sp_core::playback::PlaybackMode;

use super::rig;
use crate::playback::PlaybackEngine;
use crate::playback::pipeline::{PipelineCommand, PipelineEvent};
use crate::playback::state::PlayState;

/// Song 43 joins playlist 7 (the rig's song 42 is the other one).
async fn second_song(engine: &PlaybackEngine) {
    sqlx::query(
        "INSERT INTO videos (id, playlist_id, youtube_id, song, artist, normalized, \
         file_path, audio_file_path) VALUES (43, 7, 'yt43', 'Song B', 'Artist', 1, \
         '/tmp/sp-test-43_video.mp4', '/tmp/sp-test-43_audio.flac')",
    )
    .execute(&engine.pool)
    .await
    .unwrap();
}

async fn started(engine: &mut PlaybackEngine) {
    let event = PipelineEvent::Started {
        duration_ms: 240_000,
        position_ms: 0,
    };
    engine.handle_pipeline_event(7, event).await;
}

/// Song 42 plays (its Play answered) in `mode`; then the operator taps 43.
/// Returns the engine with every command so far read.
async fn tapped_while_a_plays(
    mode: PlaybackMode,
) -> (PlaybackEngine, crossbeam_channel::Receiver<PipelineCommand>) {
    let (mut engine, cmds) = rig().await;
    second_song(&engine).await;
    engine.pipelines.get_mut(&7).unwrap().mode = mode;
    engine.handle_play_video(7, 42, None).await;
    started(&mut engine).await;
    engine.handle_play_video(7, 43, None).await;
    let _: Vec<_> = cmds.try_iter().collect();
    (engine, cmds)
}

fn assert_tap_kept(engine: &PlaybackEngine, cmds: &crossbeam_channel::Receiver<PipelineCommand>) {
    let sent: Vec<_> = cmds.try_iter().collect();
    assert!(sent.is_empty(), "A's late end sent {sent:?}");
    let pp = &engine.pipelines[&7];
    assert_eq!(pp.current_video_id, Some(43), "the tapped song stays");
    assert!(
        matches!(pp.state, PlayState::Playing { video_id: 43 }),
        "{:?}",
        pp.state
    );
}

#[tokio::test]
async fn continuous_a_late_end_never_selects_a_song_over_the_tap() {
    let (mut engine, cmds) = tapped_while_a_plays(PlaybackMode::Continuous).await;
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    assert_tap_kept(&engine, &cmds);
    // The tapped song's own end (its Play answered) advances as always.
    started(&mut engine).await;
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    let plays = cmds
        .try_iter()
        .filter(|c| matches!(c, PipelineCommand::Play { .. }))
        .count();
    assert_eq!(plays, 1, "the next song is selected at B's own end");
}

#[tokio::test]
async fn single_and_loop_a_late_end_never_stops_or_restarts_the_tap() {
    for mode in [PlaybackMode::Single, PlaybackMode::Loop] {
        let (mut engine, cmds) = tapped_while_a_plays(mode).await;
        engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
        assert_tap_kept(&engine, &cmds);
        engine.pipelines.get_mut(&7).unwrap().cancel_title_timers();
    }
}

#[tokio::test]
async fn continuous_a_song_s_own_end_with_no_tap_advances() {
    let (mut engine, cmds) = rig().await;
    second_song(&engine).await;
    engine.pipelines.get_mut(&7).unwrap().mode = PlaybackMode::Continuous;
    engine.handle_play_video(7, 42, None).await;
    started(&mut engine).await;
    let _: Vec<_> = cmds.try_iter().collect();
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    let plays = cmds
        .try_iter()
        .filter(|c| matches!(c, PipelineCommand::Play { .. }))
        .count();
    assert_eq!(plays, 1, "a natural end selects the next song");
    assert!(engine.pipelines[&7].pending_plays.pending() > 0);
}
