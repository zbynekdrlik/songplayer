//! #378: the slideshow in the engine: an item's natural end plays the next
//! one by itself, in order, round again with the loop; nothing else does. A
//! child of `tests_trim.rs`, reusing its rig.

use sp_core::presentation_slideshow::Slideshow;
use sp_core::presentation_trim::Part;

use super::{played, rig};
use crate::playback::PlaybackEngine;
use crate::playback::pipeline::PipelineEvent;
use crate::presentation::slideshow;

/// Playlist 7 as a presentation of three items: a photo (video 42), a video
/// (43), a photo (44). Returns their item ids.
async fn presentation(engine: &PlaybackEngine) -> [i64; 3] {
    let pool = &engine.pool;
    sqlx::query("UPDATE playlists SET kind = 'presentation' WHERE id = 7")
        .execute(pool)
        .await
        .unwrap();
    for v in [43, 44] {
        sqlx::query(
            "INSERT INTO videos (id, playlist_id, youtube_id, normalized, file_path, \
             audio_file_path) VALUES (?, 7, ?, 1, ?, ?)",
        )
        .bind(v)
        .bind(format!("yt{v}"))
        .bind(format!("/tmp/sp-test-{v}_video.mp4"))
        .bind(format!("/tmp/sp-test-{v}_audio.flac"))
        .execute(pool)
        .await
        .unwrap();
    }
    let mut ids = [0; 3];
    for (n, (v, kind)) in [(42, "image"), (43, "video"), (44, "image")]
        .iter()
        .enumerate()
    {
        ids[n] = crate::presentation::store::add_item(pool, 7, *v, kind, "t", "f", 1)
            .await
            .unwrap();
    }
    ids
}

fn show(looped: bool) -> Slideshow {
    Slideshow {
        on: true,
        slide_ms: 3_000,
        fade_ms: 1_000,
        looped,
    }
}

/// Tap item `item` of video `video` as the page does (its part from the
/// store).
async fn tap(engine: &mut PlaybackEngine, video: i64, item: i64) -> Part {
    let part = crate::presentation::store::part_of(&engine.pool, 7, video, Some(item));
    let part = part.await.unwrap().unwrap();
    engine.handle_play_item(7, video, None, part).await;
    part
}

/// The item playing answered its Play (`Started`), then ended by itself.
async fn ended(engine: &mut PlaybackEngine) {
    started(engine).await;
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
}

async fn started(engine: &mut PlaybackEngine) {
    let event = PipelineEvent::Started {
        duration_ms: 1_000,
        position_ms: 0,
    };
    engine.handle_pipeline_event(7, event).await;
}

#[tokio::test]
async fn each_natural_end_plays_the_next_item_and_the_loop_goes_round() {
    let (mut engine, cmds) = rig().await;
    let items = presentation(&engine).await;
    assert!(slideshow::set(&engine.pool, 7, show(true)).await.unwrap());
    let first = tap(&mut engine, 42, items[0]).await;
    assert_eq!((first.trim.end_ms, first.xfade_ms), (Some(3_000), 1_000));
    assert_eq!(played(&cmds).unwrap().1, first);
    for (video, item) in [
        (43, items[1]),
        (44, items[2]),
        (42, items[0]),
        (43, items[1]),
    ] {
        ended(&mut engine).await;
        let (start, part) = played(&cmds).expect("the next item plays");
        assert_eq!((start, part.item), (None, Some(item)), "{video}");
        assert_eq!(engine.pipelines[&7].current_video_id, Some(video));
        assert_eq!(part.xfade_ms, 1_000);
    }
}

#[tokio::test]
async fn the_last_item_with_no_loop_stops_the_show() {
    let (mut engine, cmds) = rig().await;
    let items = presentation(&engine).await;
    slideshow::set(&engine.pool, 7, show(false)).await.unwrap();
    // A tap on the third tile goes on from there: it is the last one.
    tap(&mut engine, 44, items[2]).await;
    played(&cmds);
    ended(&mut engine).await;
    assert_eq!(played(&cmds), None, "nothing starts by itself");
}

#[tokio::test]
async fn off_the_end_starts_nothing_and_a_failure_never_advances() {
    let (mut engine, cmds) = rig().await;
    let items = presentation(&engine).await;
    tap(&mut engine, 42, items[0]).await;
    played(&cmds);
    ended(&mut engine).await;
    assert_eq!(played(&cmds), None, "the slideshow is off");
    slideshow::set(&engine.pool, 7, show(true)).await.unwrap();
    tap(&mut engine, 42, items[0]).await;
    played(&cmds);
    let failed = PipelineEvent::Error("open failed".into());
    engine.handle_pipeline_event(7, failed).await;
    assert_eq!(played(&cmds), None, "a failed item never starts the next");
    // A song (no item) never advances either.
    engine.handle_play_video(7, 42, None).await;
    played(&cmds);
    ended(&mut engine).await;
    assert_eq!(played(&cmds), None);
}

#[tokio::test]
async fn an_end_that_came_after_a_tap_is_the_old_item_s_and_never_skips_the_tap() {
    let (mut engine, cmds) = rig().await;
    let items = presentation(&engine).await;
    slideshow::set(&engine.pool, 7, show(true)).await.unwrap();
    tap(&mut engine, 42, items[0]).await;
    played(&cmds);
    started(&mut engine).await;
    // The photo ends as the operator taps the third tile: its `Ended`
    // reaches the engine after the tap, before the tap's `Started`.
    tap(&mut engine, 44, items[2]).await;
    played(&cmds);
    // A presentation plays in `single` (store.rs): its end would stop it.
    engine.pipelines.get_mut(&7).unwrap().mode = sp_core::playback::PlaybackMode::Single;
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    let sent: Vec<_> = cmds.try_iter().collect();
    assert!(sent.is_empty(), "nothing sent: no skip, no stop: {sent:?}");
    let pp = &engine.pipelines[&7];
    assert_eq!(pp.current_video_id, Some(44));
    assert!(
        matches!(
            pp.state,
            crate::playback::state::PlayState::Playing { video_id: 44 }
        ),
        "{:?}",
        pp.state
    );
    // Its own end advances (round again, loop on).
    ended(&mut engine).await;
    let (_, part) = played(&cmds).expect("the next item plays");
    assert_eq!(part.item, Some(items[0]));
}

#[tokio::test]
async fn a_slideshow_going_round_all_day_keeps_a_bounded_history() {
    let (mut engine, cmds) = rig().await;
    let items = presentation(&engine).await;
    slideshow::set(&engine.pool, 7, show(true)).await.unwrap();
    tap(&mut engine, 42, items[0]).await;
    for _ in 0..200 {
        ended(&mut engine).await;
        assert!(played(&cmds).is_some(), "it goes round");
    }
    assert_eq!(engine.pipelines[&7].history.len(), 50);
}

/// #392 gap 5: with the slideshow off, a video item whose end holds its
/// last picture PAUSES at its end (no Stop = no black, the pipeline keeps
/// the picture), the playlist reads paused, and ▶ plays the item again from
/// its start; an item that does not hold goes black as before.
#[tokio::test]
async fn a_held_end_pauses_on_the_last_picture_and_play_starts_it_again() {
    use crate::playback::pipeline::PipelineCommand;
    use crate::playback::state::PlayState;
    let (mut engine, cmds) = rig().await;
    let items = presentation(&engine).await;
    engine.pipelines.get_mut(&7).unwrap().mode = sp_core::playback::PlaybackMode::Single;
    let pool = engine.pool.clone();
    assert!(
        crate::presentation::store::set_end_hold(&pool, 7, items[1], true)
            .await
            .unwrap()
    );
    let part = tap(&mut engine, 43, items[1]).await;
    assert!(part.hold_end, "the store gives the part its end");
    played(&cmds);
    ended(&mut engine).await;
    let sent: Vec<_> = cmds.try_iter().collect();
    assert!(
        sent.iter().all(|c| !matches!(c, PipelineCommand::Stop)),
        "no Stop, no black: {sent:?}"
    );
    assert!(
        sent.iter().any(|c| matches!(c, PipelineCommand::Pause)),
        "paused: {sent:?}"
    );
    let pp = &engine.pipelines[&7];
    assert_eq!(pp.state, PlayState::WaitingForScene);
    assert_eq!(pp.paused_at, Some((43, 0)), "▶ plays it from its start");
    engine.handle_engine_play(7).await;
    let (start, again) = played(&cmds).expect("▶ plays it again");
    assert_eq!(
        (start, again.item, again.hold_end),
        (Some(0), Some(items[1]), true)
    );
    started(&mut engine).await; // the replay answered its Play

    // An item that does not hold: its end goes black (Single's Stop).
    crate::presentation::store::set_end_hold(&pool, 7, items[1], false)
        .await
        .unwrap();
    tap(&mut engine, 43, items[1]).await;
    played(&cmds);
    ended(&mut engine).await;
    let sent: Vec<_> = cmds.try_iter().collect();
    assert!(
        sent.iter().any(|c| matches!(c, PipelineCommand::Stop)),
        "black: {sent:?}"
    );
}
