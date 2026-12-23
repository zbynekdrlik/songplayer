//! #414: the point, its setting, and the program's first ON after a crash.

use super::*;
use crate::db::models::{get_setting, set_setting};
use crate::playback::PlaybackEngineConfig;
use crate::playback::pipeline::{PipelineCommand, PipelineEvent, PlaybackPipeline};
use crossbeam_channel::Receiver;
use sp_core::playback::PlaybackMode;

const PLAYLIST: i64 = 7;
/// Played before the crash; a selection picks the other, unplayed one.
const PLAYED: i64 = 42;
/// The song a selection picks.
const PICKED: i64 = 43;
/// The run that crashed.
const RUN: i64 = 7_000;
/// When the app crashed.
const CRASH: Option<i64> = Some(1_800_000_000_000);

async fn pool() -> SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    pool
}

async fn engine() -> PlaybackEngine {
    let pool = pool().await;
    sqlx::query(
        "INSERT INTO playlists (id, name, youtube_url, ndi_output_name, is_active) \
         VALUES (7, 'p', 'u', 'SP-7', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    for video in [PLAYED, PICKED] {
        sqlx::query(
            "INSERT INTO videos (id, playlist_id, youtube_id, normalized, file_path, \
             audio_file_path) VALUES (?, 7, ?, 1, '/tmp/sp414_video.mp4', '/tmp/sp414_audio.flac')",
        )
        .bind(video)
        .bind(format!("yt{video}"))
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("INSERT INTO play_history (playlist_id, video_id) VALUES (7, 42)")
        .execute(&pool)
        .await
        .unwrap();
    let (resolume_tx, _) = tokio::sync::mpsc::channel(64);
    let (ws_event_tx, _) = broadcast::channel(64);
    let mut engine = PlaybackEngine::new(PlaybackEngineConfig {
        pool,
        cache_dir: "/tmp/test-cache-point".into(),
        obs_cmd_tx: None,
        resolume_tx,
        ws_event_tx,
        presenter_client: None,
        ndi_health_registry: Default::default(),
    });
    engine.ensure_pipeline(PLAYLIST, "SP-7");
    engine.put_on_air_for_test(PLAYLIST);
    engine
}

fn point(paused: bool) -> PlayingPoint {
    PlayingPoint {
        playlist_id: PLAYLIST,
        video_id: PLAYED,
        item: None,
        position_ms: 61_500,
        paused,
        held_end: false,
        ended: false,
    }
}

/// The song played and ended, and nothing followed it.
fn ended() -> PlayingPoint {
    PlayingPoint {
        position_ms: 0,
        ended: true,
        ..point(false)
    }
}

/// The setting holds `point`, true `ago_ms` before the crash.
async fn store(pool: &SqlitePool, point: PlayingPoint, ago_ms: i64) {
    let at_ms = CRASH.unwrap() - ago_ms;
    let json = serde_json::to_string(&Stored {
        run: RUN,
        at_ms,
        point,
    })
    .unwrap();
    set_setting(pool, SETTING_PLAYING_POINT, &json)
        .await
        .unwrap();
}

/// The engine's pipeline from now on tells the test its commands.
fn listen(engine: &mut PlaybackEngine) -> Receiver<PipelineCommand> {
    let (pipeline, commands) = PlaybackPipeline::detached_for_test("SP-7");
    engine.pipelines.get_mut(&PLAYLIST).unwrap().pipeline = pipeline;
    commands
}

/// Where a video was opened and as what part, when it was paused at once.
fn opened_paused(commands: &Receiver<PipelineCommand>) -> (Option<u64>, Part) {
    match commands.try_iter().collect::<Vec<_>>().as_slice() {
        [
            PipelineCommand::Play {
                start_position_ms,
                part,
                start_paused: true,
                ..
            },
            PipelineCommand::Pause,
        ] => (*start_position_ms, *part),
        sent => panic!("no paused Play and Pause: {sent:?}"),
    }
}

/// Makes the playlist a presentation of its two videos, videos both; their
/// items.
async fn presentation(engine: &PlaybackEngine) -> [i64; 2] {
    sqlx::query("UPDATE playlists SET kind = 'presentation' WHERE id = 7")
        .execute(&engine.pool)
        .await
        .unwrap();
    let mut items = [0; 2];
    for (n, video) in [PLAYED, PICKED].into_iter().enumerate() {
        let added = crate::presentation::store::add_item(
            &engine.pool,
            PLAYLIST,
            video,
            "video",
            "t",
            "f",
            1,
        );
        items[n] = added.await.unwrap();
    }
    items
}

/// The app starts after crash `restarted` with `stored` kept, and its
/// program goes on.
async fn started(engine: &mut PlaybackEngine, stored: &PlayingPoint, restarted: Option<u32>) {
    store(&engine.pool, *stored, 5_000).await;
    engine.resume_after_crash(restarted, CRASH, RUN).await;
    on(engine).await;
}

async fn on(engine: &mut PlaybackEngine) {
    engine
        .handle_pipeline_event(PLAYLIST, PipelineEvent::OnProgram(true))
        .await;
}

#[tokio::test]
async fn after_a_crash_the_song_plays_on_where_it_was() {
    let mut engine = engine().await;
    started(&mut engine, &point(false), Some(1)).await;
    assert_eq!(engine.playing_point(), Some(point(false)));
    let pp = &engine.pipelines[&PLAYLIST];
    assert!(pp.scene_active.load(Ordering::Acquire));
    assert_eq!(pp.play_start_ms, 61_500);
}

#[tokio::test]
async fn a_paused_song_shows_its_picture_paused_until_it_is_played() {
    let mut engine = engine().await;
    let commands = listen(&mut engine);
    started(&mut engine, &point(true), Some(1)).await;
    let (from, part) = opened_paused(&commands);
    assert_eq!((from, part), (Some(61_500), Part::default()));
    assert_eq!(engine.playing_point(), Some(point(true)));
    let pp = &engine.pipelines[&PLAYLIST];
    assert!(pp.scene_active.load(Ordering::Acquire));
    // A seek while paused moves only the resume point.
    let sought = PlayingPoint {
        position_ms: 70_000,
        ..point(true)
    };
    engine.seeked(PLAYLIST, 70_000).await;
    assert_eq!(engine.playing_point(), Some(sought));
    engine.seeked(PLAYLIST, 61_500).await;
    // Cut to again, but its ON has not come yet: it is about to play.
    let scene = engine.pipelines[&PLAYLIST].scene_active.clone();
    scene.store(false, Ordering::Release);
    assert_eq!(engine.playing_point(), None);
    scene.store(true, Ordering::Release);
    engine.handle_engine_play(PLAYLIST).await;
    assert_eq!(engine.playing_point(), Some(point(false)));
}

#[tokio::test]
async fn a_paused_item_opens_with_no_transition_and_keeps_it_for_later() {
    let mut engine = engine().await;
    let [item, _] = presentation(&engine).await;
    let commands = listen(&mut engine);
    let stored = PlayingPoint {
        item: Some(item),
        ..point(true)
    };
    started(&mut engine, &stored, Some(1)).await;
    let (from, part) = opened_paused(&commands);
    assert_eq!((from, part.item), (Some(61_500), Some(item)));
    // From black, a transition's or a fade's first picture is black.
    assert_eq!((part.xfade_ms, part.fade_ms), (0, 0));
    assert_eq!(part.picture_gain(61_500.0, 61_500, 90_000), 1.0);
    let kept = engine.pipelines[&PLAYLIST].part;
    assert_eq!((kept.xfade_ms, kept.fade_ms), (1_000, 1_000));
    assert_eq!(engine.playing_point(), Some(stored));
}

#[tokio::test]
async fn an_item_held_at_its_end_shows_its_end_and_plays_from_its_start() {
    let mut before = engine().await;
    let [item, _] = presentation(&before).await;
    crate::presentation::store::set_end_hold(&before.pool, PLAYLIST, item, true)
        .await
        .unwrap();
    let part = crate::presentation::store::part_of(&before.pool, PLAYLIST, PLAYED, Some(item));
    let part = part.await.unwrap().unwrap();
    on(&mut before).await;
    before.handle_play_item(PLAYLIST, PLAYED, None, part).await;
    before
        .pipelines
        .get_mut(&PLAYLIST)
        .unwrap()
        .cached_position_ms = 89_700;
    assert!(before.hold_at_end(PLAYLIST).await);
    let stored = before.playing_point().unwrap();
    assert_eq!(
        stored,
        PlayingPoint {
            item: Some(item),
            position_ms: 89_700,
            held_end: true,
            ..point(true)
        }
    );

    let mut engine = before;
    let commands = listen(&mut engine);
    started(&mut engine, &stored, Some(1)).await;
    assert_eq!(opened_paused(&commands).0, Some(89_700));
    assert_eq!(engine.playing_point(), Some(stored));
    let paused_at = engine.pipelines[&PLAYLIST].paused_at;
    assert_eq!(paused_at, Some((PLAYED, 0)), "▶ plays it from its start");
}

#[tokio::test]
async fn a_start_after_no_crash_picks_a_song() {
    let mut engine = engine().await;
    started(&mut engine, &point(false), None).await;
    assert_eq!(engine.playing_point().unwrap().video_id, PICKED);
}

/// The other song is the played one: only the crashes keep 42 from coming.
#[tokio::test]
async fn after_a_second_crash_another_song_plays() {
    let mut engine = engine().await;
    sqlx::query("UPDATE play_history SET video_id = 43")
        .execute(&engine.pool)
        .await
        .unwrap();
    started(&mut engine, &point(false), Some(2)).await;
    assert_eq!(engine.playing_point().unwrap().video_id, PICKED);
}

/// #414 review: Loop and a custom playlist came back to the same song.
#[tokio::test]
async fn after_a_second_crash_no_mode_plays_the_same_song() {
    use PlaybackMode::{Continuous, Loop, Single};
    for (kind, mode, paused) in [
        ("youtube", Loop, false),
        ("custom", Loop, false),
        ("custom", Continuous, false),
        ("custom", Single, false),
        ("youtube", Continuous, true),
        ("youtube", Loop, true),
        ("custom", Single, true),
    ] {
        let mut engine = engine().await;
        sqlx::query("UPDATE playlists SET kind = ?, loop_video_id = 42 WHERE id = 7")
            .bind(kind)
            .execute(&engine.pool)
            .await
            .unwrap();
        for (position, video) in [PLAYED, PICKED].into_iter().enumerate() {
            sqlx::query(
                "INSERT INTO playlist_items (playlist_id, video_id, position) VALUES (7, ?, ?)",
            )
            .bind(video)
            .bind(position as i64)
            .execute(&engine.pool)
            .await
            .unwrap();
        }
        engine.pipelines.get_mut(&PLAYLIST).unwrap().mode = mode;
        let commands = listen(&mut engine);
        started(&mut engine, &point(paused), Some(2)).await;
        let next = PlayingPoint {
            video_id: PICKED,
            position_ms: 0,
            ..point(paused)
        };
        let what = format!("{kind} {mode:?} paused {paused}");
        assert_eq!(engine.playing_point(), Some(next), "{what}");
        if paused {
            // #414 review: a silent program stays silent.
            assert_eq!(opened_paused(&commands), (Some(0), Part::default()));
        }
    }
}

/// The program is silent, on, and only ▶ ends that.
async fn assert_stays_silent(engine: &mut PlaybackEngine, commands: &Receiver<PipelineCommand>) {
    assert_eq!(engine.playing_point(), Some(ended()));
    let pp = &engine.pipelines[&PLAYLIST];
    assert!(pp.scene_active.load(Ordering::Acquire));
    assert_eq!(pp.state, PlayState::WaitingForScene);
    // A song that arrives starts only a playlist that never had one.
    engine.on_video_processed("yt43").await;
    assert!(commands.is_empty());
    engine.handle_engine_play(PLAYLIST).await;
    assert_eq!(engine.playing_point().unwrap().video_id, PICKED);
}

#[tokio::test]
async fn a_program_whose_song_ended_stays_silent_after_a_crash() {
    let mut before = engine().await;
    let _commands = listen(&mut before);
    before.pipelines.get_mut(&PLAYLIST).unwrap().mode = PlaybackMode::Single;
    on(&mut before).await;
    let started = PipelineEvent::Started {
        duration_ms: 90_000,
        position_ms: 0,
    };
    before.handle_pipeline_event(PLAYLIST, started).await;
    before
        .handle_pipeline_event(PLAYLIST, PipelineEvent::Ended)
        .await;
    let left = PlayingPoint {
        video_id: PICKED,
        ..ended()
    };
    assert_eq!(before.playing_point(), Some(left));
    // Cut to, but its ON has not come yet: it is about to play.
    let pp = &before.pipelines[&PLAYLIST];
    pp.scene_active.store(false, Ordering::Release);
    assert_eq!(before.playing_point(), None);

    for restarted in [1, 2] {
        let mut engine = engine().await;
        let commands = listen(&mut engine);
        self::started(&mut engine, &ended(), Some(restarted)).await;
        assert_stays_silent(&mut engine, &commands).await;
    }
}

/// #414 review: with no next song, nothing is sent and the song goes on.
#[tokio::test]
async fn a_song_that_goes_on_after_a_skip_has_not_ended() {
    let mut engine = engine().await;
    let commands = listen(&mut engine);
    sqlx::query("UPDATE playlists SET kind = 'custom' WHERE id = 7")
        .execute(&engine.pool)
        .await
        .unwrap();
    engine.pipelines.get_mut(&PLAYLIST).unwrap().mode = PlaybackMode::Single;
    on(&mut engine).await;
    engine.handle_play_video(PLAYLIST, PLAYED, None).await;
    let started = PipelineEvent::Started {
        duration_ms: 90_000,
        position_ms: 0,
    };
    engine.handle_pipeline_event(PLAYLIST, started).await;
    assert_eq!(commands.try_iter().count(), 1);
    engine.apply_event(PLAYLIST, PlayEvent::Skip).await;
    assert!(commands.is_empty());
    assert_eq!(engine.playing_point(), None);
    engine
        .handle_pipeline_event(PLAYLIST, PipelineEvent::Ended)
        .await;
    assert_eq!(engine.playing_point(), Some(ended()));
    // The next one fails, and nothing follows it either.
    engine.handle_play_video(PLAYLIST, PLAYED, None).await;
    let failed = PipelineEvent::Error("no such file".to_string());
    engine.handle_pipeline_event(PLAYLIST, failed).await;
    assert_eq!(engine.playing_point(), Some(ended()));
}

/// Nothing there can play any more: black until ▶, not a later download.
#[tokio::test]
async fn a_paused_program_with_nothing_to_open_stays_silent() {
    let mut engine = engine().await;
    let commands = listen(&mut engine);
    sqlx::query("UPDATE videos SET normalized = 0")
        .execute(&engine.pool)
        .await
        .unwrap();
    started(&mut engine, &point(true), Some(2)).await;
    assert_eq!(engine.playing_point(), Some(ended()));
    sqlx::query("UPDATE videos SET normalized = 1")
        .execute(&engine.pool)
        .await
        .unwrap();
    assert_stays_silent(&mut engine, &commands).await;
}

/// Songs that cannot be opened: the next one waits for its time, and a start
/// after a crash tries at once.
#[tokio::test]
async fn a_program_that_waits_to_try_again_is_not_silent_on_purpose() {
    let mut engine = engine().await;
    let _commands = listen(&mut engine);
    on(&mut engine).await;
    for _ in 0..3 {
        assert!(engine.playing_point().is_some());
        let failed = PipelineEvent::Error("no such file".to_string());
        engine.handle_pipeline_event(PLAYLIST, failed).await;
    }
    assert!(engine.pipelines[&PLAYLIST].failures.retry.is_some());
    assert_eq!(engine.playing_point(), None);
}

/// Only the first ON plays on, also when the program has left again by then.
#[tokio::test]
async fn an_on_that_came_too_late_ends_the_claim() {
    let mut engine = engine().await;
    engine.on_air = Default::default();
    engine.on_air.publish([PLAYLIST].into(), Some(PLAYLIST));
    engine.on_air.publish([].into(), None);
    started(&mut engine, &point(false), Some(1)).await;
    assert_eq!(engine.claim, None);
    engine.on_air.publish([PLAYLIST].into(), Some(PLAYLIST));
    on(&mut engine).await;
    assert_eq!(engine.playing_point().unwrap().video_id, PICKED);
}

#[tokio::test]
async fn after_a_second_crash_a_presentation_goes_to_its_next_item() {
    for paused in [false, true] {
        let mut engine = engine().await;
        let items = presentation(&engine).await;
        let trim = sp_core::presentation_trim::Trim {
            start_ms: Some(2_000),
            end_ms: None,
        };
        sqlx::query("UPDATE presentation_items SET start_ms = ? WHERE id = ?")
            .bind(2_000)
            .bind(items[1])
            .execute(&engine.pool)
            .await
            .unwrap();
        // The next one starts, whatever its own end does.
        crate::presentation::store::set_end_hold(&engine.pool, PLAYLIST, items[1], true)
            .await
            .unwrap();
        let stored = PlayingPoint {
            item: Some(items[0]),
            held_end: paused,
            ..point(paused)
        };
        started(&mut engine, &stored, Some(2)).await;
        let next = PlayingPoint {
            video_id: PICKED,
            item: Some(items[1]),
            position_ms: 2_000,
            ..point(paused)
        };
        assert_eq!(engine.playing_point(), Some(next));
        assert_eq!(engine.pipelines[&PLAYLIST].part.trim, trim);
    }
}

#[tokio::test]
async fn the_only_item_of_a_presentation_plays_again() {
    let mut engine = engine().await;
    let [item, other] = presentation(&engine).await;
    crate::presentation::store::remove(&engine.pool, PLAYLIST, other)
        .await
        .unwrap();
    let stored = PlayingPoint {
        item: Some(item),
        ..point(false)
    };
    started(&mut engine, &stored, Some(3)).await;
    let again = PlayingPoint {
        position_ms: 0,
        ..stored
    };
    assert_eq!(engine.playing_point(), Some(again));
}

/// A point of an earlier run is not the crash's.
#[tokio::test]
async fn only_a_point_of_the_run_that_crashed_is_played_on() {
    let pool = pool().await;
    let on = Some(Claim::PlayOn(point(false)));
    for (ago_ms, claim) in [(30_000, on), (30_001, None)] {
        store(&pool, point(false), ago_ms).await;
        assert_eq!(
            claim_after(&pool, Some(1), CRASH, RUN).await,
            claim,
            "{ago_ms}"
        );
    }
    assert_eq!(claim_after(&pool, None, CRASH, RUN).await, None);
    // A song that crashes as it opens may not be written: an older point
    // names it.
    let past = Some(Claim::StepPast(point(false)));
    assert_eq!(claim_after(&pool, Some(2), CRASH, RUN).await, past);
    store(&pool, point(false), 0).await;
    assert_eq!(
        claim_after(&pool, Some(1), None, RUN).await,
        None,
        "no crash"
    );
}

/// Its position is not the crash's, its silence is.
#[tokio::test]
async fn an_old_or_undated_point_keeps_only_its_silence() {
    let pool = pool().await;
    let held = PlayingPoint {
        held_end: true,
        ..point(true)
    };
    let paused = PlayingPoint {
        position_ms: 0,
        ..point(true)
    };
    for (stored, kept) in [(held, paused), (ended(), ended())] {
        for (ago_ms, crash) in [(30_001, CRASH), (0, None)] {
            store(&pool, stored, ago_ms).await;
            let claim = claim_after(&pool, Some(1), crash, RUN).await;
            assert_eq!(claim, Some(Claim::PlayOn(kept)));
        }
    }
}

/// #414 review: silent in the evening, started anew in the morning, and two
/// crashes before that run's first point: it is to play.
#[tokio::test]
async fn a_silence_ends_with_the_run_it_was_of() {
    let held = PlayingPoint {
        held_end: true,
        ..point(true)
    };
    for stored in [ended(), point(true), held] {
        let mut engine = engine().await;
        store(&engine.pool, stored, 5_000).await;
        engine.resume_after_crash(Some(2), CRASH, RUN + 1).await;
        on(&mut engine).await;
        let plays = PlayingPoint {
            video_id: PICKED,
            position_ms: 0,
            ..point(false)
        };
        assert_eq!(engine.playing_point(), Some(plays));
        let pool = &engine.pool;
        let first = claim_after(pool, Some(1), CRASH, RUN + 1).await;
        assert_eq!(first, None, "nothing of that run is known");
        let second = claim_after(pool, Some(2), CRASH, RUN + 1).await;
        let heard = PlayingPoint {
            paused: false,
            held_end: false,
            ended: false,
            ..stored
        };
        assert_eq!(second, Some(Claim::StepPast(heard)));
        // Only the operator starts an item, and in this run nobody did.
        let item = PlayingPoint {
            item: Some(5),
            ..stored
        };
        store(pool, item, 5_000).await;
        let second = claim_after(pool, Some(2), CRASH, RUN + 1).await;
        assert_eq!(second, None);
    }
}

/// Paused, its position not known: it opens at its start point.
#[tokio::test]
async fn an_item_with_no_known_position_opens_at_its_start_point() {
    let mut engine = engine().await;
    let [item, _] = presentation(&engine).await;
    sqlx::query("UPDATE presentation_items SET start_ms = 2000")
        .execute(&engine.pool)
        .await
        .unwrap();
    let commands = listen(&mut engine);
    let stored = PlayingPoint {
        item: Some(item),
        ..point(true)
    };
    store(&engine.pool, stored, 60_000).await;
    engine.resume_after_crash(Some(1), CRASH, RUN).await;
    on(&mut engine).await;
    assert_eq!(opened_paused(&commands).0, Some(2_000));
}

/// The program came back on something else (a camera): the operator's later
/// cut to the playlist starts it as any cut does.
#[tokio::test]
async fn a_cut_after_the_program_s_first_value_plays_nothing_on() {
    let mut engine = engine().await;
    engine.on_air = Default::default();
    engine.on_air.publish([].into(), None);
    engine.on_air.publish([PLAYLIST].into(), Some(PLAYLIST));
    started(&mut engine, &point(false), Some(1)).await;
    assert_eq!(engine.playing_point().unwrap().video_id, PICKED);
}

/// Another song plays, or opens paused where the one that is gone was.
#[tokio::test]
async fn a_song_that_is_gone_is_not_resumed() {
    for paused in [false, true] {
        let mut engine = engine().await;
        let gone = PlayingPoint {
            video_id: 999,
            ..point(paused)
        };
        started(&mut engine, &gone, Some(1)).await;
        let plays = engine.playing_point().map(|p| (p.video_id, p.paused));
        assert_eq!(plays, Some((PICKED, paused)));
    }
}

/// Only the operator starts an item of a presentation (#362).
#[tokio::test]
async fn an_item_that_is_gone_leaves_the_presentation_silent() {
    for paused in [false, true] {
        let mut engine = engine().await;
        let commands = listen(&mut engine);
        let items = presentation(&engine).await;
        let gone = PlayingPoint {
            item: Some(items[1] + 1),
            ..point(paused)
        };
        started(&mut engine, &gone, Some(1)).await;
        assert!(commands.is_empty(), "paused {paused}");
        assert_eq!(
            engine.pipelines[&PLAYLIST].state,
            PlayState::WaitingForScene
        );
    }
}

#[tokio::test]
async fn a_program_that_starts_on_another_playlist_ends_the_claim() {
    let mut engine = engine().await;
    let other = PlayingPoint {
        playlist_id: 8,
        ..point(false)
    };
    started(&mut engine, &other, Some(1)).await;
    assert_eq!(engine.playing_point().unwrap().video_id, PICKED);
    assert_eq!(engine.claim, None);
}

#[tokio::test]
async fn an_unreadable_point_is_none() {
    let pool = pool().await;
    assert_eq!(claim_after(&pool, Some(2), CRASH, RUN).await, None);
    for stored in ["null", "{"] {
        set_setting(&pool, SETTING_PLAYING_POINT, stored)
            .await
            .unwrap();
        let claim = claim_after(&pool, Some(2), CRASH, RUN).await;
        assert_eq!(claim, None, "{stored}");
    }
}

#[tokio::test]
async fn nothing_on_program_or_nothing_played_is_no_point() {
    let mut engine = engine().await;
    assert_eq!(engine.playing_point(), None);
    on(&mut engine).await;
    assert!(engine.playing_point().is_some());
    engine.on_air.publish([].into(), None);
    assert_eq!(engine.playing_point(), None);
}

/// The stored point becomes `want` within 10 s.
async fn stored_becomes(pool: &SqlitePool, want: &str) {
    for _ in 0..1000 {
        let stored = get_setting(pool, SETTING_PLAYING_POINT).await.unwrap();
        if stored.as_deref() == Some(want) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never stored: {want}");
}

#[tokio::test]
async fn the_point_is_stored_with_its_time_and_nothing_only_once() {
    let pool = pool().await;
    let (shutdown, _) = broadcast::channel(1);
    let mut keeper = start(&pool, &shutdown, RUN);
    keeper.due().await;
    let next = futures::poll!(std::pin::pin!(keeper.due()));
    assert!(next.is_pending(), "the next one is EVERY away");
    let mut watched = keeper.tx.subscribe();
    keeper.tell(None, 1);
    assert!(!watched.has_changed().unwrap(), "nothing played before");
    // A paused song's point stays true: told again, with its time.
    for at_ms in [2, 3] {
        keeper.tell(Some(point(true)), at_ms);
        assert!(watched.has_changed().unwrap());
        let point = point(true);
        assert_eq!(
            *watched.borrow_and_update(),
            Some(Stored {
                run: RUN,
                at_ms,
                point
            })
        );
    }
    let json = serde_json::to_string(&*keeper.tx.borrow()).unwrap();
    stored_becomes(&pool, &json).await;
    keeper.tell(None, 4);
    assert_eq!(*watched.borrow_and_update(), None);
    stored_becomes(&pool, "null").await;
}

#[tokio::test]
async fn something_else_that_plays_is_told_at_once() {
    let (shutdown, _) = broadcast::channel(1);
    let keeper = start(&pool().await, &shutdown, RUN);
    let told = || keeper.tx.borrow().map(|kept| (kept.at_ms, kept.point));
    keeper.tell_new(None, 1);
    assert_eq!(told(), None);
    keeper.tell_new(Some(point(false)), 2);
    assert_eq!(told(), Some((2, point(false))));
    // The same song further on waits for the tick; so does "nothing plays".
    let later = PlayingPoint {
        position_ms: 70_000,
        ..point(false)
    };
    keeper.tell_new(Some(later), 3);
    keeper.tell_new(None, 3);
    assert_eq!(told(), Some((2, point(false))));
    let held = PlayingPoint {
        paused: true,
        ..later
    };
    // #414 review: silent from now on, or no longer: a crash within the tick
    // must not start it, nor keep it silent.
    let item = PlayingPoint {
        item: Some(5),
        ..held
    };
    for (at_ms, new) in (4..).zip([held, ended(), later, item]) {
        keeper.tell_new(Some(new), at_ms);
        assert_eq!(told(), Some((at_ms, new)));
    }
    let end = PlayingPoint {
        held_end: true,
        ..item
    };
    keeper.tell_new(Some(end), 9);
    assert_eq!(told(), Some((7, item)), "still silent: it waits");
}
