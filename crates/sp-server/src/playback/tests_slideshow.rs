//! #378: the slideshow in the engine: an item's natural end plays the next
//! one by itself, in order, round again with the loop; nothing else does. A
//! child of `tests_trim.rs`, reusing its rig.

use sp_core::playback::PlaybackMode;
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

/// #415: a web page has no file, and there is no page host: asked to play
/// one, the engine sends the pipeline nothing and the item keeps playing;
/// the slideshow passes over it.
#[tokio::test]
async fn a_web_page_is_never_opened_and_the_show_passes_over_it() {
    let (mut engine, cmds) = rig().await;
    let items = presentation(&engine).await;
    let pool = engine.pool.clone();
    let page = sp_core::web_page::WebPage::default();
    let (page, video) = crate::presentation::store::add_web_page(&pool, 7, "w", &page, 1)
        .await
        .unwrap();
    let order = [items[0], page, items[1], items[2]];
    assert!(
        crate::presentation::store::reorder(&pool, 7, &order)
            .await
            .unwrap()
    );
    slideshow::set(&pool, 7, show(true)).await.unwrap();
    tap(&mut engine, 42, items[0]).await;
    assert!(played(&cmds).is_some());

    tap(&mut engine, video, page).await;
    assert_eq!(cmds.try_iter().count(), 0, "the pipeline hears nothing");
    let out = &engine.pipelines[&7];
    assert_eq!(out.current_video_id, Some(42));
    assert_eq!(out.part.item, Some(items[0]));

    ended(&mut engine).await;
    assert_eq!(played(&cmds).unwrap().1.item, Some(items[1]));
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

/// #392 gap 5 review: what a held item does next. Video 43 (item 2 of the
/// presentation) holds its end, plays from a start point of 2 s, and gets
/// a `Position` past it before it ends, so the pause's own snapshot (the
/// position) differs from the item's start.
async fn held_item(engine: &mut PlaybackEngine, cmds: &Cmds, start_ms: u64) -> i64 {
    use sp_core::presentation_trim::Trim;
    let items = presentation(engine).await;
    let pool = engine.pool.clone();
    let points = Trim {
        start_ms: Some(start_ms),
        end_ms: None,
    };
    assert!(
        crate::presentation::store::set_trim(&pool, 7, items[1], points)
            .await
            .unwrap()
    );
    crate::presentation::store::set_end_hold(&pool, 7, items[1], true)
        .await
        .unwrap();
    tap(engine, 43, items[1]).await;
    played(cmds);
    started(engine).await;
    let tick = PipelineEvent::Position {
        position_ms: start_ms + 4_900,
        duration_ms: 10_000,
    };
    engine.handle_pipeline_event(7, tick).await;
    items[1]
}

type Cmds = crossbeam_channel::Receiver<crate::playback::pipeline::PipelineCommand>;

/// A hold pauses (no Stop: the pipeline keeps the picture).
fn paused_not_stopped(cmds: &Cmds) {
    use crate::playback::pipeline::PipelineCommand;
    let sent: Vec<_> = cmds.try_iter().collect();
    assert!(
        sent.iter().all(|c| !matches!(c, PipelineCommand::Stop)),
        "no Stop, no black: {sent:?}"
    );
    assert!(
        sent.iter().any(|c| matches!(c, PipelineCommand::Pause)),
        "paused: {sent:?}"
    );
}

/// ▶ plays the held item again from its start point, not from where the
/// pause's own snapshot put it (the last position, 6.9 s).
#[tokio::test]
async fn a_held_end_resumes_from_the_item_s_start_point() {
    let (mut engine, cmds) = rig().await;
    engine.pipelines.get_mut(&7).unwrap().mode = sp_core::playback::PlaybackMode::Single;
    let item = held_item(&mut engine, &cmds, 2_000).await;
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    paused_not_stopped(&cmds);
    assert_eq!(engine.pipelines[&7].paused_at, Some((43, 2_000)));
    engine.handle_engine_play(7).await;
    let (start, part) = played(&cmds).expect("▶ plays it again");
    assert_eq!((start, part.item), (Some(2_000), Some(item)));
}

/// Continuous mode (the Dashboard's Player offers the mode select): the end
/// holds too, and ▶ plays it again. Loop replays the item at its end.
#[tokio::test]
async fn a_held_end_holds_in_continuous_mode_and_loop_replays_it() {
    use sp_core::playback::PlaybackMode;
    let (mut engine, cmds) = rig().await;
    engine.pipelines.get_mut(&7).unwrap().mode = PlaybackMode::Continuous;
    let item = held_item(&mut engine, &cmds, 2_000).await;
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    paused_not_stopped(&cmds);
    assert_eq!(engine.pipelines[&7].paused_at, Some((43, 2_000)));
    engine.handle_engine_play(7).await;
    assert_eq!(played(&cmds).map(|p| p.1.item), Some(Some(item)));

    started(&mut engine).await;
    engine.pipelines.get_mut(&7).unwrap().mode = PlaybackMode::Loop;
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    let (_, part) = played(&cmds).expect("Loop plays it again");
    // Review round 2: in Loop the end never holds, so its picture fades out
    // as any item's (`hold_end` cleared at the Play).
    assert_eq!((part.item, part.hold_end), (Some(item), false));
    assert_eq!(engine.pipelines[&7].paused_at, None, "Loop never pauses");
}

/// A seek while the item holds its end moves where ▶ plays it from (the
/// pipeline is idle after the end: it reports no seek of its own).
#[tokio::test]
async fn a_seek_while_held_moves_where_play_starts_it() {
    let (mut engine, cmds) = rig().await;
    engine.pipelines.get_mut(&7).unwrap().mode = sp_core::playback::PlaybackMode::Single;
    held_item(&mut engine, &cmds, 2_000).await;
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    paused_not_stopped(&cmds);
    engine.seek(7, 4_000);
    assert_eq!(engine.pipelines[&7].paused_at, Some((43, 4_000)));
    engine.handle_engine_play(7).await;
    assert_eq!(played(&cmds).map(|p| p.0), Some(Some(4_000)));
}

/// ▶ after a held end plays the item as it is NOW: a start point moved or a
/// hold switched off while it held is taken.
#[tokio::test]
async fn play_after_a_held_end_takes_the_item_as_it_is_now() {
    use sp_core::presentation_trim::Trim;
    let (mut engine, cmds) = rig().await;
    engine.pipelines.get_mut(&7).unwrap().mode = sp_core::playback::PlaybackMode::Single;
    let item = held_item(&mut engine, &cmds, 2_000).await;
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    paused_not_stopped(&cmds);
    let pool = engine.pool.clone();
    let points = Trim {
        start_ms: Some(3_000),
        end_ms: None,
    };
    crate::presentation::store::set_trim(&pool, 7, item, points)
        .await
        .unwrap();
    crate::presentation::store::set_end_hold(&pool, 7, item, false)
        .await
        .unwrap();
    engine.handle_engine_play(7).await;
    let (start, part) = played(&cmds).expect("▶ plays it again");
    assert_eq!(
        (start, part.trim.start_ms, part.hold_end),
        (Some(3_000), Some(3_000), false)
    );
}

/// An item that ends while its playlist is held off program through a
/// transition (#215) pauses there: its ▶ still plays it again from its
/// start, never from its end (which would end it again at once).
#[tokio::test]
async fn an_item_that_ends_inside_a_transition_hold_resumes_from_its_start() {
    let (mut engine, cmds) = rig().await;
    engine.pipelines.get_mut(&7).unwrap().mode = sp_core::playback::PlaybackMode::Single;
    held_item(&mut engine, &cmds, 2_000).await;
    let task = tokio::spawn(std::future::pending::<()>()).abort_handle();
    engine.pipelines.get_mut(&7).unwrap().scene_off_due = Some((1, task));
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    paused_not_stopped(&cmds);
    assert_eq!(engine.pipelines[&7].paused_at, Some((43, 2_000)));
}

/// Review round 2: a Play holds its end only where the end will hold, so
/// the picture fades out wherever it does not: Loop plays it again, and a
/// slideshow item after it plays next. With neither, it holds.
#[tokio::test]
async fn an_end_that_will_not_hold_fades_its_picture_out() {
    use sp_core::playback::PlaybackMode;
    let (mut engine, cmds) = rig().await;
    engine.pipelines.get_mut(&7).unwrap().mode = PlaybackMode::Loop;
    let item = held_item(&mut engine, &cmds, 2_000).await;
    tap(&mut engine, 43, item).await;
    assert_eq!(played(&cmds).map(|p| p.1.hold_end), Some(false), "Loop");

    engine.pipelines.get_mut(&7).unwrap().mode = PlaybackMode::Single;
    assert!(slideshow::set(&engine.pool, 7, show(false)).await.unwrap());
    tap(&mut engine, 43, item).await;
    assert_eq!(
        played(&cmds).map(|p| p.1.hold_end),
        Some(false),
        "photo 44 plays next"
    );
    let off = Slideshow {
        on: false,
        ..show(false)
    };
    assert!(slideshow::set(&engine.pool, 7, off).await.unwrap());
    tap(&mut engine, 43, item).await;
    assert_eq!(played(&cmds).map(|p| p.1.hold_end), Some(true), "it holds");
}

/// Review round 2: a seek while held that lands exactly on the old start
/// point is still the operator's place: ▶ plays from it, even after the
/// start point moved.
#[tokio::test]
async fn a_seek_to_the_old_start_while_held_is_kept_when_the_start_moves() {
    use sp_core::presentation_trim::Trim;
    let (mut engine, cmds) = rig().await;
    engine.pipelines.get_mut(&7).unwrap().mode = PlaybackMode::Single;
    let item = held_item(&mut engine, &cmds, 2_000).await;
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    paused_not_stopped(&cmds);
    engine.seek(7, 2_000);
    let points = Trim {
        start_ms: Some(3_000),
        end_ms: None,
    };
    crate::presentation::store::set_trim(&engine.pool, 7, item, points)
        .await
        .unwrap();
    engine.handle_engine_play(7).await;
    assert_eq!(played(&cmds).map(|p| p.0), Some(Some(2_000)));
}

/// Review round 2: a held seek tells the bar at once; and once ▶ played the
/// item again, a pause and a seek go to the pipeline as for any item (the
/// Play ended the hold).
#[tokio::test]
async fn a_held_seek_is_told_and_after_play_a_seek_reaches_the_pipeline() {
    use crate::playback::pipeline::PipelineCommand;
    use crate::playback::state::PlayEvent;
    use sp_core::ws::ServerMsg;
    let (mut engine, cmds) = rig().await;
    engine.pipelines.get_mut(&7).unwrap().mode = PlaybackMode::Single;
    held_item(&mut engine, &cmds, 2_000).await;
    engine.handle_pipeline_event(7, PipelineEvent::Ended).await;
    paused_not_stopped(&cmds);
    let mut ws = engine.ws_event_tx.subscribe();
    engine.seek(7, 4_000);
    let told: Vec<u64> = std::iter::from_fn(|| ws.try_recv().ok())
        .filter_map(|m| match m {
            ServerMsg::NowPlaying { position_ms, .. } => Some(position_ms),
            _ => None,
        })
        .collect();
    assert_eq!(told, [4_000], "the bar is told");
    let sent: Vec<_> = cmds.try_iter().collect();
    assert!(
        sent.iter()
            .all(|c| !matches!(c, PipelineCommand::Seek { .. })),
        "the idle pipeline is not asked: {sent:?}"
    );

    engine.handle_engine_play(7).await;
    played(&cmds);
    started(&mut engine).await;
    engine.apply_event(7, PlayEvent::SceneOff).await;
    engine.seek(7, 5_000);
    let sent: Vec<_> = cmds.try_iter().collect();
    assert!(
        sent.iter()
            .any(|c| matches!(c, PipelineCommand::Seek { position_ms: 5_000 })),
        "a seek after the replay goes to the pipeline: {sent:?}"
    );
}

/// Review round 3: a resume after a pause derives the hold from the item's
/// STORED choice again: a Play that cleared it (a slideshow item after it,
/// Loop) does not keep it cleared once that no longer applies.
#[tokio::test]
async fn a_resume_derives_the_hold_from_the_stored_choice_again() {
    use crate::playback::state::PlayEvent;
    let (mut engine, cmds) = rig().await;
    engine.pipelines.get_mut(&7).unwrap().mode = PlaybackMode::Single;
    let item = held_item(&mut engine, &cmds, 2_000).await;
    assert!(slideshow::set(&engine.pool, 7, show(false)).await.unwrap());
    tap(&mut engine, 43, item).await;
    assert_eq!(
        played(&cmds).map(|p| p.1.hold_end),
        Some(false),
        "44 follows"
    );
    started(&mut engine).await;
    engine.apply_event(7, PlayEvent::SceneOff).await;
    let off = Slideshow {
        on: false,
        ..show(false)
    };
    assert!(slideshow::set(&engine.pool, 7, off).await.unwrap());
    engine.handle_engine_play(7).await;
    assert_eq!(
        played(&cmds).map(|p| p.1.hold_end),
        Some(true),
        "nothing follows any more"
    );

    started(&mut engine).await;
    engine.pipelines.get_mut(&7).unwrap().mode = PlaybackMode::Loop;
    tap(&mut engine, 43, item).await;
    assert_eq!(played(&cmds).map(|p| p.1.hold_end), Some(false), "Loop");
    started(&mut engine).await;
    engine.apply_event(7, PlayEvent::SceneOff).await;
    engine.pipelines.get_mut(&7).unwrap().mode = PlaybackMode::Single;
    engine.handle_engine_play(7).await;
    assert_eq!(played(&cmds).map(|p| p.1.hold_end), Some(true), "Single");
}

/// Review round 3: Previous is a Play too: with a slideshow item after the
/// item it plays, that item's end does not hold.
#[tokio::test]
async fn previous_holds_an_end_only_where_it_will_hold() {
    let (mut engine, cmds) = rig().await;
    engine.pipelines.get_mut(&7).unwrap().mode = PlaybackMode::Single;
    let item = held_item(&mut engine, &cmds, 2_000).await;
    assert!(slideshow::set(&engine.pool, 7, show(false)).await.unwrap());
    let items = crate::presentation::store::items(&engine.pool, 7)
        .await
        .unwrap();
    let last = items.iter().find(|i| i.video_id == 44).unwrap().id;
    tap(&mut engine, 44, last).await;
    played(&cmds);
    started(&mut engine).await;
    engine.handle_previous(7).await;
    let (_, part) = played(&cmds).expect("Previous plays 43 again");
    assert_eq!((part.item, part.hold_end), (Some(item), false));
}
