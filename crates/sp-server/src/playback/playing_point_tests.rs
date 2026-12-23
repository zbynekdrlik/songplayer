//! #414: the point, its setting, and the program's first ON after a crash.

use super::*;
use crate::db::models::{get_setting, set_setting};
use crate::playback::PlaybackEngineConfig;
use crate::playback::pipeline::PipelineEvent;

const PLAYLIST: i64 = 7;
/// Played before the crash; a selection picks the other, unplayed one.
const PLAYED: i64 = 42;
/// The song a selection picks.
const PICKED: i64 = 43;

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
    }
}

/// The app starts after crash `restarted` with `stored` kept, and its
/// program goes on.
async fn started(engine: &mut PlaybackEngine, stored: &PlayingPoint, restarted: Option<u32>) {
    let json = serde_json::to_string(stored).unwrap();
    set_setting(&engine.pool, SETTING_PLAYING_POINT, &json)
        .await
        .unwrap();
    engine.resume_after_crash(restarted).await;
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
async fn a_paused_song_stays_paused_there_until_it_is_played() {
    let mut engine = engine().await;
    started(&mut engine, &point(true), Some(1)).await;
    assert_eq!(engine.playing_point(), Some(point(true)));
    let pp = &engine.pipelines[&PLAYLIST];
    assert!(pp.scene_active.load(Ordering::Acquire));
    assert_eq!(pp.pending_plays.pending(), 0, "nothing was played");
    engine.handle_engine_play(PLAYLIST).await;
    assert_eq!(engine.playing_point(), Some(point(false)));
}

#[tokio::test]
async fn any_other_start_picks_a_song() {
    // A normal start, and a second crash in a row.
    for restarted in [None, Some(2)] {
        let mut engine = engine().await;
        started(&mut engine, &point(false), restarted).await;
        assert_eq!(engine.playing_point().unwrap().video_id, PICKED);
    }
}

#[tokio::test]
async fn a_song_or_an_item_that_is_gone_is_not_resumed() {
    let gone = PlayingPoint {
        video_id: 999,
        ..point(true)
    };
    let no_item = PlayingPoint {
        item: Some(5),
        ..point(true)
    };
    for stored in [gone, no_item] {
        let mut engine = engine().await;
        started(&mut engine, &stored, Some(1)).await;
        assert_eq!(engine.playing_point().unwrap().video_id, PICKED);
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
    assert_eq!(engine.resume_point, None);
}

#[tokio::test]
async fn an_unreadable_point_is_none() {
    let pool = pool().await;
    assert_eq!(point_after(&pool, Some(1)).await, None);
    for stored in ["null", "{"] {
        set_setting(&pool, SETTING_PLAYING_POINT, stored)
            .await
            .unwrap();
        assert_eq!(point_after(&pool, Some(1)).await, None, "{stored}");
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
async fn a_changed_point_is_stored_and_an_unchanged_one_is_not_written_again() {
    let pool = pool().await;
    let (shutdown, _) = broadcast::channel(1);
    let mut keeper = start(&pool, &shutdown);
    keeper.due().await;
    let next = futures::poll!(std::pin::pin!(keeper.due()));
    assert!(next.is_pending(), "the next one is EVERY away");
    keeper.tell(Some(point(false)));
    let json = serde_json::to_string(&point(false)).unwrap();
    stored_becomes(&pool, &json).await;

    let mut watched = keeper.tx.subscribe();
    keeper.tell(Some(point(false)));
    assert!(!watched.has_changed().unwrap());
    keeper.tell(None);
    assert!(watched.has_changed().unwrap());
    assert_eq!(*watched.borrow_and_update(), None);
    stored_becomes(&pool, "null").await;
}
