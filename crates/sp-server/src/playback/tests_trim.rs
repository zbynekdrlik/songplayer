//! #376: a trimmed presentation item in the engine: what its Play carries,
//! what a resume keeps, that the next Play forgets it, the title's hide point
//! and the dashboard's bar while paused. A child of `tests_scene_change.rs`,
//! reusing its rig.

use std::time::Duration;

use crossbeam_channel::Receiver;
use sp_core::presentation_trim::{Part, Trim};
use sp_core::ws::ServerMsg;

use super::{Window, play, test_engine};
use crate::playback::PlaybackEngine;
use crate::playback::pipeline::{PipelineCommand, PipelineEvent, PlaybackPipeline};

const PART: Part = Part {
    trim: Trim {
        start_ms: Some(60_000),
        end_ms: Some(90_000),
    },
    fade_ms: 1_000,
    still: false,
    item: None,
    xfade_ms: 0,
    hold_end: false,
    place: sp_core::fit::Place::Target,
};

/// Playlist 7 with song 42 and a pipeline whose commands the test reads.
async fn rig() -> (PlaybackEngine, Receiver<PipelineCommand>) {
    let (mut engine, _rx) = test_engine(&[(7, 42, "Song")]).await;
    play(&mut engine, 7, 42, Window::OtherSong);
    let (pipeline, cmds) = PlaybackPipeline::detached_for_test("SP-7");
    engine.pipelines.get_mut(&7).unwrap().pipeline = pipeline;
    (engine, cmds)
}

/// The last Play sent: where it starts and its part.
fn played(cmds: &Receiver<PipelineCommand>) -> Option<(Option<u64>, Part)> {
    cmds.try_iter()
        .filter_map(|c| match c {
            PipelineCommand::Play {
                start_position_ms,
                part,
                ..
            } => Some((start_position_ms, part)),
            _ => None,
        })
        .last()
}

async fn started(engine: &mut PlaybackEngine, position_ms: u64) {
    let event = PipelineEvent::Started {
        duration_ms: 240_000,
        position_ms,
    };
    engine.handle_pipeline_event(7, event).await;
}

/// #380: the seek bar's pictures hold `SONG_FILES` while ffmpeg runs. No play
/// path may wait for it: a tap, ▶ after a pause, the next song, a cut.
#[tokio::test]
async fn no_play_path_waits_for_the_song_files() {
    let _held = crate::downloader::cache::SONG_FILES.lock().await;
    let all = async {
        let (mut engine, cmds) = rig().await;
        engine.handle_play_item(7, 42, None, PART).await;
        assert!(played(&cmds).is_some(), "a tap");
        started(&mut engine, 60_000).await;
        engine.pipelines.get_mut(&7).unwrap().paused_at = Some((42, 72_000));
        engine.handle_engine_play(7).await;
        assert!(played(&cmds).is_some(), "a resume");
        started(&mut engine, 72_000).await;
        let skip = crate::EngineCommand::Skip { playlist_id: 7 };
        crate::engine_dispatch::dispatch(&mut engine, skip).await;
        assert!(played(&cmds).is_some(), "a skip");
        // #385: the skip's Play answered, so the end is its song's own.
        started(&mut engine, 0).await;
        engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
        assert!(played(&cmds).is_some(), "the next song");
        for on_program in [false, true] {
            engine.handle_scene_change(7, on_program).await;
        }
        engine.pipelines.get_mut(&7).unwrap().cancel_title_timers();
    };
    let done = tokio::time::timeout(Duration::from_secs(20), all).await;
    assert!(done.is_ok(), "a play path waited for the song files");
}

/// How long after its show point (1.5 s) the title hides.
fn title_shown_for(engine: &PlaybackEngine) -> Duration {
    let clock = engine.pipelines[&7].title_clock.expect("the song's clock");
    clock.hide_at.expect("a hide point") - clock.show_at
}

#[tokio::test]
async fn a_tap_starts_at_the_start_point_and_a_resume_keeps_the_points() {
    let (mut engine, cmds) = rig().await;
    engine.handle_play_item(7, 42, None, PART).await;
    assert_eq!(played(&cmds), Some((Some(60_000), PART)));

    // Paused at 1:12: ▶ goes on from there, not from the start point.
    engine.pipelines.get_mut(&7).unwrap().paused_at = Some((42, 72_000));
    engine.handle_engine_play(7).await;
    assert_eq!(played(&cmds), Some((Some(72_000), PART)));

    // The same video played as a song plays whole, and so does its resume.
    engine.handle_play_video(7, 42, None).await;
    assert_eq!(played(&cmds), Some((None, Part::default())));
    engine.pipelines.get_mut(&7).unwrap().paused_at = Some((42, 5_000));
    engine.handle_engine_play(7).await;
    assert_eq!(played(&cmds), Some((Some(5_000), Part::default())));
}

/// ⏮ and Loop's replay (the Dashboard's Player of a presentation) start at
/// the start point too; a song's start where they always did.
#[tokio::test]
async fn previous_and_a_replay_play_the_item_s_part() {
    use crate::playback::state::PlayAction;
    let (mut engine, cmds) = rig().await;
    engine.handle_play_item(7, 42, None, PART).await;
    engine.execute_action(7, PlayAction::ReplayCurrent).await;
    assert_eq!(played(&cmds), Some((Some(60_000), PART)));

    let whole = Some((None, Part::default()));
    engine.handle_play_video(7, 42, None).await;
    engine.execute_action(7, PlayAction::ReplayCurrent).await;
    assert_eq!(played(&cmds), whole);

    engine.pipelines.get_mut(&7).unwrap().history.push_back(42);
    engine.handle_previous(7).await;
    assert_eq!(played(&cmds), whole, "no item: a song");
    sqlx::query(
        "INSERT INTO presentation_items \
         (playlist_id, video_id, position, item_kind, title, added_at_ms, start_ms, end_ms) \
         VALUES (7, 42, 0, 'video', 't', 1, 60000, 90000)",
    )
    .execute(&engine.pool)
    .await
    .unwrap();
    engine.pipelines.get_mut(&7).unwrap().history.push_back(42);
    engine.handle_previous(7).await;
    // #378: the part names the item it plays; #392: it crossfades in by
    // the presentation's fade (the stored default, 1 s), slideshow off too;
    // gap 3: it is placed by the item's stored mode (the default `fit`).
    let item = Part {
        item: Some(1),
        xfade_ms: 1_000,
        hold_end: false,
        place: sp_core::fit::Place::Fit,
        ..PART
    };
    assert_eq!(played(&cmds), Some((Some(60_000), item)));
}

#[tokio::test]
async fn the_title_hides_before_the_end_point_unless_the_item_is_sought_past_it() {
    let (mut engine, _cmds) = rig().await;
    engine.handle_play_item(7, 42, None, PART).await;
    started(&mut engine, 60_000).await;
    assert_eq!(title_shown_for(&engine), Duration::from_millis(25_000));

    // Sought past the end point, the item plays to the file's end (4:00).
    let before = tokio::time::Instant::now();
    let past = PipelineEvent::Seeked {
        position_ms: 100_000,
    };
    engine.handle_pipeline_event(7, past).await;
    let hide = engine.pipelines[&7].title_clock.unwrap().hide_at.unwrap();
    assert!(hide >= before + Duration::from_millis(136_500));
    engine.pipelines.get_mut(&7).unwrap().cancel_title_timers();
}

/// The positions the dashboard was told of playlist 7.
fn told(rx: &mut tokio::sync::broadcast::Receiver<ServerMsg>) -> Vec<u64> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|m| match m {
            ServerMsg::NowPlaying { position_ms, .. } => Some(position_ms),
            _ => None,
        })
        .collect()
}

/// "Začiatok tu" reads the bar: it must show the start, the picture a pause
/// holds and a seek made while paused, at once. The resume point stays the
/// pause's own; a pause an earlier Play left is not told.
#[tokio::test]
async fn the_bar_shows_the_start_the_paused_picture_and_a_paused_seek() {
    let (mut engine, _cmds) = rig().await;
    let mut ws = engine.ws_event_tx.subscribe();
    engine.handle_play_item(7, 42, None, PART).await;
    started(&mut engine, 60_000).await;
    assert_eq!(told(&mut ws), [60_000]);

    let late = PipelineEvent::PausedOn {
        position_ms: 61_000,
    };
    engine.handle_pipeline_event(7, late).await;
    assert_eq!(told(&mut ws), [0_u64; 0], "it plays: no pause is told");

    engine.pipelines.get_mut(&7).unwrap().paused_at = Some((42, 72_000));
    let paused = PipelineEvent::PausedOn {
        position_ms: 72_433,
    };
    engine.handle_pipeline_event(7, paused).await;
    assert_eq!(told(&mut ws), [72_433]);
    assert_eq!(engine.pipelines[&7].paused_at, Some((42, 72_000)));

    let sought = PipelineEvent::Seeked {
        position_ms: 80_000,
    };
    engine.handle_pipeline_event(7, sought).await;
    assert_eq!(told(&mut ws), [80_000]);
    engine.pipelines.get_mut(&7).unwrap().cancel_title_timers();
}

#[path = "tests_lone_sound.rs"]
mod lone_sound;
#[path = "tests_slideshow.rs"]
mod slideshow;

#[path = "tests_late_end.rs"]
mod late_end;
