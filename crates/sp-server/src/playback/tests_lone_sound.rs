//! #449: a presentation whose only item is a sound that arrives on the network
//! ("Hudba z Windows") starts it on a cut: there is nothing else to choose. A
//! child of `tests_trim.rs`, reusing its rig.

use sp_core::ndi_item::NdiItem;

use super::{played, rig};
use crate::playback::{PlayEvent, PlayState, PlaybackEngine};

/// Playlist 7 as a presentation that played nothing since the start, with one
/// input per source in `sources`. Returns their videos.
async fn presentation(engine: &mut PlaybackEngine, sources: &[&str]) -> Vec<i64> {
    sqlx::query("UPDATE playlists SET kind = 'presentation' WHERE id = 7")
        .execute(&engine.pool)
        .await
        .unwrap();
    let mut videos = Vec::new();
    for source in sources {
        videos.push(add(engine, source).await.1);
    }
    let pp = engine.pipelines.get_mut(&7).unwrap();
    pp.current_video_id = None;
    pp.state = PlayState::WaitingForScene;
    pp.scene_active
        .store(false, std::sync::atomic::Ordering::Release);
    videos
}

async fn add(engine: &PlaybackEngine, source: &str) -> (i64, i64) {
    let input = NdiItem {
        source: source.to_string(),
        dante: true,
        ..NdiItem::default()
    };
    crate::presentation::ndi::add_ndi(&engine.pool, 7, "Hudba", &input, 1)
        .await
        .unwrap()
}

fn playing(engine: &PlaybackEngine) -> Option<i64> {
    match engine.pipelines[&7].state {
        PlayState::Playing { video_id } => Some(video_id),
        _ => None,
    }
}

#[tokio::test]
async fn a_cut_starts_the_only_sound() {
    let (mut engine, cmds) = rig().await;
    let videos = presentation(&mut engine, &[""]).await;
    engine.handle_scene_change(7, true).await;
    assert_eq!(playing(&engine), Some(videos[0]));
    let (_, part) = played(&cmds).expect("its Play");
    assert!(part.still, "it stands, as after a tap");
    assert!(part.item.is_some());
}

#[tokio::test]
async fn a_picture_or_a_choice_waits_for_the_tap() {
    for sources in [&["ALEX (OBS)"][..], &["", ""], &["", "ALEX (OBS)"], &[]] {
        let (mut engine, cmds) = rig().await;
        presentation(&mut engine, sources).await;
        engine.handle_scene_change(7, true).await;
        assert_eq!(playing(&engine), None, "{sources:?}");
        assert!(played(&cmds).is_none(), "{sources:?}");
    }
}

#[tokio::test]
async fn one_the_operator_paused_stays_paused() {
    let (mut engine, cmds) = rig().await;
    let videos = presentation(&mut engine, &[""]).await;
    engine.handle_scene_change(7, true).await;
    engine.handle_command(7, PlayEvent::SceneOff).await;
    engine.handle_scene_change(7, false).await;
    assert!(played(&cmds).is_some());
    engine.handle_scene_change(7, true).await;
    assert_eq!(playing(&engine), None);
    assert!(played(&cmds).is_none(), "{videos:?} waits for ▶");
}

#[tokio::test]
async fn one_added_in_place_of_another_starts() {
    let (mut engine, _cmds) = rig().await;
    let old = add(&engine, "").await;
    presentation(&mut engine, &[]).await;
    engine.pipelines.get_mut(&7).unwrap().current_video_id = Some(old.1);
    let removed = crate::presentation::store::remove(&engine.pool, 7, old.0).await;
    assert!(removed.unwrap());
    let new = add(&engine, "").await;
    engine.handle_scene_change(7, true).await;
    assert_eq!(playing(&engine), Some(new.1));
}

#[tokio::test]
async fn one_that_stopped_by_itself_starts_again_on_the_next_cut() {
    for stopped in [PlayEvent::Skip, PlayEvent::VideoEnded] {
        let (mut engine, _cmds) = rig().await;
        let videos = presentation(&mut engine, &[""]).await;
        engine.handle_scene_change(7, true).await;
        engine.handle_command(7, stopped.clone()).await;
        assert_eq!(playing(&engine), None, "{stopped:?}");
        engine.handle_scene_change(7, false).await;
        engine.handle_scene_change(7, true).await;
        assert_eq!(playing(&engine), Some(videos[0]), "{stopped:?}");
    }
}

#[tokio::test]
async fn one_that_plays_is_not_started_anew() {
    let (mut engine, cmds) = rig().await;
    presentation(&mut engine, &[""]).await;
    engine.handle_scene_change(7, true).await;
    assert!(played(&cmds).is_some());
    engine.handle_scene_change(7, true).await;
    assert!(played(&cmds).is_none(), "one Play");
}
