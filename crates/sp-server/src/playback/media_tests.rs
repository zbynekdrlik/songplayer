//! #415: the engine plays web pages beside a presentation's other items.

use std::sync::atomic::Ordering;

use crossbeam_channel::Receiver;
use sp_core::playback::PlaybackMode;
use sp_core::presentation_slideshow::Slideshow;
use sp_core::web_page::WebPage;

use super::*;
use crate::playback::PlaybackEngineConfig;
use crate::playback::pipeline::{PipelineCommand, PipelineEvent, PlaybackPipeline};
use crate::playback::state::PlayEvent;
use crate::presentation::{slideshow, store};
use crate::web_host::tests::SHOWS_PAGES;

struct Rig {
    engine: PlaybackEngine,
    host: Arc<WebHost>,
    commands: Receiver<PipelineCommand>,
    id: i64,
    /// `(item, video)`: a photo and two pages.
    items: [(i64, i64); 3],
}

async fn rig() -> Rig {
    SHOWS_PAGES.set(true);
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    let id = store::create(&pool, "p").await.unwrap();
    let photo: i64 = sqlx::query_scalar(
        "INSERT INTO videos (playlist_id, youtube_id, normalized, file_path, audio_file_path) \
         VALUES (?, 'up000000001', 1, 'v', 'a') RETURNING id",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let item = store::add_item(&pool, id, photo, "image", "t", "f", 1);
    let mut items = [(item.await.unwrap(), photo); 3];
    for (n, at) in items.iter_mut().enumerate().skip(1) {
        let page = WebPage {
            url: format!("https://p{n}.sk/"),
            ..WebPage::default()
        };
        *at = store::add_web_page(&pool, id, "w", &page, 1).await.unwrap();
    }
    let (resolume_tx, _) = tokio::sync::mpsc::channel(64);
    let (ws_event_tx, _) = tokio::sync::broadcast::channel(64);
    let mut engine = PlaybackEngine::new(PlaybackEngineConfig {
        pool,
        cache_dir: "/tmp/test-cache-media".into(),
        obs_cmd_tx: None,
        resolume_tx,
        ws_event_tx,
        presenter_client: None,
        ndi_health_registry: Default::default(),
    });
    let host = Arc::new(WebHost::default());
    engine.set_web_host(host.clone());
    engine.ensure_pipeline(id, "SP-p");
    engine.put_on_air_for_test(id);
    let (pipeline, commands) = PlaybackPipeline::detached_for_test("SP-p");
    engine.pipelines.get_mut(&id).unwrap().pipeline = pipeline;
    Rig {
        engine,
        host,
        commands,
        id,
        items,
    }
}

impl Rig {
    async fn tap(&mut self, n: usize) {
        let (item, video) = self.items[n];
        let part = store::part_of(&self.engine.pool, self.id, video, Some(item));
        let part = part.await.unwrap().unwrap();
        self.engine
            .handle_play_item(self.id, video, None, part)
            .await;
    }

    async fn event(&mut self, event: PipelineEvent) {
        self.engine.handle_pipeline_event(self.id, event).await;
    }

    async fn started(&mut self) {
        self.event(PipelineEvent::Started {
            duration_ms: 1,
            position_ms: 0,
        })
        .await;
    }

    /// What the last Play plays, and its item; `None`: no Play came.
    fn played(&self) -> Option<(Media, Option<i64>)> {
        let plays = self.commands.try_iter().filter_map(|c| match c {
            PipelineCommand::Play { media, part, .. } => Some((media, part.item)),
            _ => None,
        });
        plays.last()
    }

    /// The loaded pages, `true` for the live ones.
    fn pages(&self) -> Vec<bool> {
        self.host.status().pages.iter().map(|p| p.live).collect()
    }

    fn page_played(&self, n: usize) {
        let (media, item) = self.played().expect("a Play");
        let Media::Page(feed) = media else {
            panic!("no page: {media:?}");
        };
        assert_eq!(item, Some(self.items[n].0));
        let live = self.host.status().pages.into_iter().find(|p| p.live);
        assert!(Arc::ptr_eq(&feed, &live.expect("a live page").feed));
    }
}

#[tokio::test]
async fn a_tap_plays_a_page_and_the_next_one_is_loaded_ahead() {
    let mut rig = rig().await;
    rig.tap(0).await;
    let (media, _) = rig.played().unwrap();
    assert_eq!(format!("{media:?}"), "v + a");
    assert_eq!(rig.pages(), [false], "the page after the photo loads ahead");
    rig.tap(1).await;
    rig.page_played(1);
    assert_eq!(rig.pages(), [true, false]);
    rig.tap(2).await;
    rig.page_played(2);
    assert_eq!(rig.pages(), [false, true]);
}

#[tokio::test]
async fn an_ndi_input_plays_until_another_item_or_a_stop() {
    let mut rig = rig().await;
    let settings = sp_core::ndi_item::NdiItem {
        source: "A (x)".to_string(),
        gain_db: -2.0,
        ..Default::default()
    };
    let pool = rig.engine.pool.clone();
    let added = crate::presentation::ndi::add_ndi(&pool, rig.id, "n", &settings, 1).await;
    rig.items[2] = added.unwrap();
    assert!(can_play(&pool, rig.items[2].1).await.unwrap());
    rig.tap(1).await;
    let registry = rig.engine.ndi_health_registry.clone();
    let shown = |id| registry.ndi_item(id);
    assert!(shown(rig.id).is_none());
    rig.tap(2).await;
    let (media, item) = rig.played().expect("a Play");
    assert_eq!(format!("{media:?}"), "NDI A (x)");
    let Media::Ndi(live) = media else {
        panic!("no NDI input: {media:?}");
    };
    assert_eq!(item, Some(live.item_id));
    assert_eq!(live.feed().gain_db(), -2.0);
    assert!(Arc::ptr_eq(&live, &shown(rig.id).unwrap()));
    assert_eq!(rig.pages(), [false, false], "the page is left");
    rig.started().await;
    rig.engine.seek(rig.id, 5_000);
    assert_eq!(rig.commands.try_iter().count(), 0, "no place to seek to");
    rig.engine.apply_event(rig.id, PlayEvent::SceneOff).await;
    assert!(shown(rig.id).is_none());
    rig.tap(2).await;
    assert!(shown(rig.id).is_some());
    rig.tap(0).await;
    assert!(shown(rig.id).is_none());
}

#[tokio::test]
async fn an_item_without_files_that_is_no_page_says_so() {
    let rig = rig().await;
    let video: i64 = sqlx::query_scalar(
        "INSERT INTO videos (playlist_id, youtube_id, normalized) \
         VALUES (?, 'up000000002', 0) RETURNING id",
    )
    .bind(rig.id)
    .fetch_one(&rig.engine.pool)
    .await
    .unwrap();
    let none = rig.engine.look_up(rig.id, video, Some(rig.items[0].0));
    assert!(matches!(none.await, Err(NoMedia::NoFiles)));
}

#[tokio::test]
async fn a_page_is_left_when_nothing_of_it_plays_and_comes_back() {
    let mut rig = rig().await;
    rig.tap(1).await;
    rig.started().await;
    // Off program it is paused.
    rig.engine.apply_event(rig.id, PlayEvent::SceneOff).await;
    assert_eq!(rig.pages(), [false, false], "loaded, not live");
    rig.played();
    rig.engine.handle_engine_play(rig.id).await;
    rig.page_played(1);
    rig.tap(0).await;
    assert_eq!(rig.pages(), [false, false]);
    // The item before.
    rig.engine.handle_previous(rig.id).await;
    rig.page_played(1);
    rig.engine.remove_pipeline(rig.id);
    assert_eq!(rig.pages(), [false, false]);
}

#[tokio::test]
async fn a_seek_leaves_a_page_that_plays_alone() {
    let mut rig = rig().await;
    let seeks = |rig: &Rig| {
        let all = rig.commands.try_iter();
        all.filter(|c| matches!(c, PipelineCommand::Seek { .. }))
            .count()
    };
    rig.tap(1).await;
    rig.started().await;
    rig.engine.seek(rig.id, 5_000);
    assert_eq!(seeks(&rig), 0);
    rig.tap(0).await;
    rig.started().await;
    rig.engine.seek(rig.id, 5_000);
    assert_eq!(seeks(&rig), 1, "a photo or a video is sought");
}

#[tokio::test]
async fn the_slideshow_goes_from_a_page_to_a_page() {
    let mut rig = rig().await;
    let show = Slideshow {
        on: true,
        looped: true,
        ..Slideshow::default()
    };
    let set = slideshow::set(&rig.engine.pool, rig.id, show).await;
    assert!(set.unwrap());
    rig.tap(1).await;
    for next in [2, 0, 1] {
        rig.started().await;
        rig.played();
        rig.event(PipelineEvent::Ended).await;
        let (media, item) = rig.played().expect("the next item");
        assert_eq!(item, Some(rig.items[next].0));
        assert_eq!(matches!(media, Media::Page(_)), next != 0);
    }
}

#[tokio::test]
async fn a_loop_plays_the_page_again() {
    let mut rig = rig().await;
    rig.engine
        .handle_command(rig.id, PlayEvent::SetMode(PlaybackMode::Loop))
        .await;
    rig.tap(2).await;
    rig.started().await;
    rig.played();
    rig.event(PipelineEvent::Ended).await;
    rig.page_played(2);
}

#[tokio::test]
async fn without_a_page_host_a_page_does_not_play() {
    let mut rig = rig().await;
    let pool = rig.engine.pool.clone();
    assert!(can_play(&pool, rig.items[1].1).await.unwrap());
    let after = |pool, id, item| async move { slideshow::item_after(pool, id, item, true).await };
    let photo = rig.items[0].0;
    let next = after(&pool, rig.id, photo).await.unwrap();
    assert_eq!(next, Some(rig.items[1]));

    SHOWS_PAGES.set(false);
    assert!(!can_play(&pool, rig.items[1].1).await.unwrap());
    assert!(can_play(&pool, rig.items[0].1).await.unwrap());
    let next = after(&pool, rig.id, photo).await.unwrap();
    assert_eq!(next, Some(rig.items[0]), "the pages are left out");
    rig.engine.set_web_host(rig.host.clone());
    rig.tap(1).await;
    assert!(rig.played().is_none());
    rig.tap(0).await;
    assert!(rig.played().is_some());
    assert!(rig.pages().is_empty());
}

/// Live on resolume-snv, 24.12.2026: a page cut away from stood still on its last
/// picture when the program came back to it. A live item has no place to go on
/// from by hand: it goes on by itself, as a browser source in OBS did.
#[tokio::test]
async fn a_page_goes_on_when_the_program_comes_back_to_it() {
    let mut rig = rig().await;
    let id = rig.id;
    rig.tap(1).await;
    rig.started().await;
    rig.page_played(1);
    rig.engine.handle_scene_change(id, false).await;
    assert!(rig.engine.pipelines[&id].paused_at.is_some());
    assert!(rig.played().is_none(), "off program nothing plays");
    rig.engine.handle_scene_change(id, true).await;
    rig.page_played(1);
    // Already playing: another press of the scene plays nothing anew.
    rig.started().await;
    rig.engine.handle_scene_change(id, true).await;
    assert!(rig.played().is_none());
}

/// What the operator paused stays paused through a cut away and back, also
/// when the pause came while it was off program.
#[tokio::test]
async fn a_page_the_operator_paused_waits_for_play() {
    let mut rig = rig().await;
    let id = rig.id;
    rig.tap(1).await;
    rig.started().await;
    rig.engine.handle_command(id, PlayEvent::SceneOff).await;
    rig.played();
    rig.engine.handle_scene_change(id, false).await;
    rig.engine.handle_scene_change(id, true).await;
    assert!(rig.played().is_none());
    rig.engine.handle_engine_play(id).await;
    rig.page_played(1);
    rig.started().await;
    rig.engine.handle_scene_change(id, false).await;
    rig.engine.handle_command(id, PlayEvent::SceneOff).await;
    rig.engine.handle_scene_change(id, true).await;
    assert!(rig.played().is_none());
}

/// A file keeps its place and waits for ▶ (#378).
#[tokio::test]
async fn a_file_stays_paused_when_the_program_comes_back_to_it() {
    let mut rig = rig().await;
    let id = rig.id;
    rig.tap(0).await;
    rig.started().await;
    rig.engine.handle_scene_change(id, false).await;
    rig.played();
    rig.engine.handle_scene_change(id, true).await;
    assert!(rig.played().is_none());
    assert!(rig.engine.pipelines[&id].paused_at.is_some());
}

/// The Player names an item by its title; the wall gets no song title of it.
#[tokio::test]
async fn an_item_without_a_song_is_named_by_its_title_on_the_dashboard_only() {
    let mut rig = rig().await;
    let (events, mut told) = tokio::sync::broadcast::channel(64);
    rig.engine.ws_event_tx = events;
    rig.tap(1).await;
    rig.started().await;
    let playing = |position_ms| PipelineEvent::Position {
        position_ms,
        duration_ms: 1,
    };
    rig.engine
        .pipelines
        .get_mut(&rig.id)
        .unwrap()
        .last_now_playing_broadcast = None;
    rig.event(playing(500)).await;
    let mut names = Vec::new();
    while let Ok(event) = told.try_recv() {
        if let sp_core::ws::ServerMsg::NowPlaying { song, .. } = event {
            names.push(song);
        }
    }
    assert_eq!(names, ["w", "w"]);
    assert_eq!(rig.engine.pipelines[&rig.id].stage_title(), ("", ""));
}

/// A file that is two items has a title in each: the one that plays is named.
#[tokio::test]
async fn of_two_items_of_one_file_the_playing_one_is_named() {
    let mut rig = rig().await;
    let (_, photo) = rig.items[0];
    let again = store::add_item(&rig.engine.pool, rig.id, photo, "image", "again", "f", 1);
    rig.items[1] = (again.await.unwrap(), photo);
    for (n, title) in [(0, "t"), (1, "again")] {
        rig.tap(n).await;
        rig.started().await;
        assert_eq!(rig.engine.pipelines[&rig.id].cached_item_title, title);
    }
}

/// Its time runs out while the program fades away from it: it pauses there,
/// and goes on when the program comes back.
#[tokio::test]
async fn a_page_that_ends_in_the_fade_away_goes_on_when_the_program_comes_back() {
    let mut rig = rig().await;
    let id = rig.id;
    rig.tap(1).await;
    rig.started().await;
    let pp = rig.engine.pipelines.get_mut(&id).unwrap();
    pp.scene_active.store(false, Ordering::Release);
    pp.scene_off_due = Some((1, tokio::spawn(async {}).abort_handle()));
    rig.event(PipelineEvent::Ended).await;
    rig.played();
    assert!(rig.engine.pipelines[&id].paused_at.is_some());
    rig.engine.handle_scene_change(id, true).await;
    rig.page_played(1);
}
