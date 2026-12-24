//! Video selection with support for Continuous, Single, and Loop modes.

use rand::seq::SliceRandom;
use sp_core::playback::PlaybackMode;
use sqlx::SqlitePool;

use crate::db::models;
use crate::playback::failure_backoff::{PickPool, pick_pool};

pub struct VideoSelector;

impl VideoSelector {
    /// Select next video for a playlist based on playback mode.
    /// Returns the video id (from `videos.id`) or `None` if nothing should
    /// play next. Custom playlists use `playlist_items` ordered by position
    /// and advance `playlists.current_position` as a side-effect. A youtube
    /// pick leaves out the songs in `avoid` while another one can be picked
    /// (#229: the song just sent and the songs that failed to open since the
    /// last start, which are not recorded as played; the pure rule is
    /// `failure_backoff::pick_pool`). A custom playlist (by position) and Loop
    /// mode look at `avoid` only with no current song: #414, a start after
    /// crashes in a row leaves out the song that played then.
    pub async fn select_next(
        pool: &SqlitePool,
        playlist_id: i64,
        mode: PlaybackMode,
        current_video_id: Option<i64>,
        avoid: &[i64],
    ) -> Result<Option<i64>, sqlx::Error> {
        // Read the playlist kind to branch cleanly. Missing row → None.
        let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM playlists WHERE id = ?")
            .bind(playlist_id)
            .fetch_optional(pool)
            .await?;
        let Some(kind) = kind else { return Ok(None) };

        match kind.as_str() {
            "custom" => {
                Self::select_next_custom(pool, playlist_id, mode, current_video_id, avoid).await
            }
            // #362: a presentation plays only what the operator taps (and ▶
            // resumes a paused item from its own point). A cut to its scene,
            // an item's end, a skip or a failed item never start one by
            // themselves; an item playing off program when "Na program"
            // cuts to it simply goes on, now on the wall.
            crate::presentation::PRESENTATION_KIND => Ok(None),
            _ => match mode {
                PlaybackMode::Loop => {
                    if let Some(id) = current_video_id {
                        return Ok(Some(id));
                    }
                    // #229 follow-up: after a restart, the song it looped.
                    let looped = super::loop_memory::remembered(pool, playlist_id).await?;
                    if let Some(id) = looped.filter(|id| !avoid.contains(id)) {
                        return Ok(Some(id));
                    }
                    Self::select_random_unplayed(pool, playlist_id, avoid).await
                }
                PlaybackMode::Continuous | PlaybackMode::Single => {
                    Self::select_random_unplayed(pool, playlist_id, avoid).await
                }
            },
        }
    }

    /// Custom playlist selection using `playlist_items` + `current_position`.
    async fn select_next_custom(
        pool: &SqlitePool,
        playlist_id: i64,
        mode: PlaybackMode,
        current_video_id: Option<i64>,
        avoid: &[i64],
    ) -> Result<Option<i64>, sqlx::Error> {
        match mode {
            PlaybackMode::Loop => match current_video_id {
                Some(id) => Ok(Some(id)),
                // #229 follow-up: after a restart, the song it looped; #414:
                // or the item after it.
                None => match super::loop_memory::remembered(pool, playlist_id).await? {
                    Some(id) if avoid.contains(&id) => {
                        Self::first_custom(pool, playlist_id, avoid).await
                    }
                    looped => Ok(looped),
                },
            },
            // #414: a program that would stay black goes on after crashes too.
            PlaybackMode::Single if current_video_id.is_none() && !avoid.is_empty() => {
                Self::first_custom(pool, playlist_id, avoid).await
            }
            PlaybackMode::Single => Ok(None),
            // After a restart nothing is current: its position plays first.
            PlaybackMode::Continuous if current_video_id.is_none() => {
                Self::first_custom(pool, playlist_id, avoid).await
            }
            PlaybackMode::Continuous => {
                let next_pos = Self::current_position(pool, playlist_id).await? + 1;

                let next_vid: Option<i64> = sqlx::query_scalar(
                    "SELECT video_id FROM playlist_items
                     WHERE playlist_id = ? AND position = ?",
                )
                .bind(playlist_id)
                .bind(next_pos)
                .fetch_optional(pool)
                .await?;

                if let Some(vid) = next_vid {
                    Self::set_current_position(pool, playlist_id, next_pos).await?;
                    return Ok(Some(vid));
                }

                // Past the last item → wrap to position 0 so the playlist
                // loops back to the start. Without this, a custom playlist
                // at `current_position == MAX(position)` stays permanently
                // at "no videos available for selection" — the user hit
                // this on ytlive (scene detection found the playlist but
                // selector returned None forever).
                let first_vid: Option<i64> = sqlx::query_scalar(
                    "SELECT video_id FROM playlist_items
                     WHERE playlist_id = ? AND position = 0",
                )
                .bind(playlist_id)
                .fetch_optional(pool)
                .await?;
                if first_vid.is_some() {
                    Self::set_current_position(pool, playlist_id, 0).await?;
                }
                Ok(first_vid)
            }
        }
    }

    /// The first item of a custom playlist after a restart: the one at
    /// `current_position`, or, #414, the next one round the list that is not
    /// in `avoid`. With all of them to avoid it is the current one again.
    async fn first_custom(
        pool: &SqlitePool,
        playlist_id: i64,
        avoid: &[i64],
    ) -> Result<Option<i64>, sqlx::Error> {
        let from = Self::current_position(pool, playlist_id).await?;
        let round: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT position, video_id FROM playlist_items WHERE playlist_id = ? \
             ORDER BY position < ?, position",
        )
        .bind(playlist_id)
        .bind(from)
        .fetch_all(pool)
        .await?;
        let wanted = round.iter().find(|(_, video)| !avoid.contains(video));
        let Some((position, video)) = wanted.or(round.first()) else {
            return Ok(None);
        };
        Self::set_current_position(pool, playlist_id, *position).await?;
        Ok(Some(*video))
    }

    async fn current_position(pool: &SqlitePool, playlist_id: i64) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar("SELECT current_position FROM playlists WHERE id = ?")
            .bind(playlist_id)
            .fetch_one(pool)
            .await
    }

    async fn set_current_position(
        pool: &SqlitePool,
        playlist_id: i64,
        position: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE playlists SET current_position = ? WHERE id = ?")
            .bind(position)
            .bind(playlist_id)
            .execute(pool)
            .await?;
        Ok(())
    }

    /// Pick a random normalized video that hasn't been played yet, leaving
    /// out `avoid` while another one can be picked. With none left, clear
    /// history and start fresh (`failure_backoff::pick_pool`).
    async fn select_random_unplayed(
        pool: &SqlitePool,
        playlist_id: i64,
        avoid: &[i64],
    ) -> Result<Option<i64>, sqlx::Error> {
        let unplayed = models::get_unplayed_normalized_video_ids(pool, playlist_id).await?;
        let all = models::get_normalized_video_ids(pool, playlist_id).await?;
        let candidates = match pick_pool(&unplayed, &all, avoid) {
            PickPool::Unplayed(songs) => songs,
            PickPool::Restart(songs) if songs.is_empty() => return Ok(None),
            PickPool::Restart(songs) => {
                // All played (or only songs to avoid left) — clear history
                // and start fresh.
                models::clear_play_history(pool, playlist_id).await?;
                songs
            }
        };

        let mut rng = rand::thread_rng();
        let chosen = candidates.choose(&mut rng).copied();
        Ok(chosen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    /// Helper: create pool, run migrations, insert playlist + N normalized videos.
    async fn setup_with_videos(count: usize) -> (SqlitePool, i64, Vec<i64>) {
        let pool = db::create_memory_pool().await.unwrap();
        db::run_migrations(&pool).await.unwrap();

        let playlist = db::models::insert_playlist(&pool, "Test", "https://yt.com/pl")
            .await
            .unwrap();

        let mut video_ids = Vec::new();
        for i in 0..count {
            let vid = db::models::upsert_video(
                &pool,
                playlist.id,
                &format!("yt_{i}"),
                Some(&format!("Song {i}")),
            )
            .await
            .unwrap();

            // Mark as normalized.
            sqlx::query("UPDATE videos SET normalized = 1, file_path = ? WHERE id = ?")
                .bind(format!("/cache/song_{i}.mp4"))
                .bind(vid.id)
                .execute(&pool)
                .await
                .unwrap();

            video_ids.push(vid.id);
        }

        (pool, playlist.id, video_ids)
    }

    #[tokio::test]
    async fn continuous_selects_from_unplayed() {
        let (pool, playlist_id, video_ids) = setup_with_videos(3).await;

        let mut selected = std::collections::HashSet::new();
        for _ in 0..3 {
            let vid =
                VideoSelector::select_next(&pool, playlist_id, PlaybackMode::Continuous, None, &[])
                    .await
                    .unwrap()
                    .expect("should select a video");

            assert!(video_ids.contains(&vid), "selected unknown video {vid}");
            selected.insert(vid);

            // Record play so next selection picks a different one.
            db::models::record_play(&pool, playlist_id, vid)
                .await
                .unwrap();
        }

        assert_eq!(selected.len(), 3, "all 3 videos should have been selected");
    }

    #[tokio::test]
    async fn continuous_resets_when_all_played() {
        let (pool, playlist_id, video_ids) = setup_with_videos(3).await;

        // Play all 3.
        for &vid_id in &video_ids {
            db::models::record_play(&pool, playlist_id, vid_id)
                .await
                .unwrap();
        }

        // Next selection should still work (history cleared internally).
        let vid =
            VideoSelector::select_next(&pool, playlist_id, PlaybackMode::Continuous, None, &[])
                .await
                .unwrap();
        assert!(vid.is_some(), "should get a video after reset");
        assert!(video_ids.contains(&vid.unwrap()));
    }

    #[tokio::test]
    async fn continuous_single_video() {
        let (pool, playlist_id, video_ids) = setup_with_videos(1).await;

        let vid =
            VideoSelector::select_next(&pool, playlist_id, PlaybackMode::Continuous, None, &[])
                .await
                .unwrap()
                .expect("should select the only video");
        assert_eq!(vid, video_ids[0]);

        // After playing it, reset should allow re-selection.
        db::models::record_play(&pool, playlist_id, vid)
            .await
            .unwrap();
        let vid2 =
            VideoSelector::select_next(&pool, playlist_id, PlaybackMode::Continuous, None, &[])
                .await
                .unwrap()
                .expect("should re-select after reset");
        assert_eq!(vid2, video_ids[0]);
    }

    #[tokio::test]
    async fn loop_returns_current() {
        let (pool, playlist_id, video_ids) = setup_with_videos(3).await;

        let vid = VideoSelector::select_next(
            &pool,
            playlist_id,
            PlaybackMode::Loop,
            Some(video_ids[1]),
            &[],
        )
        .await
        .unwrap()
        .expect("should return current video");
        assert_eq!(vid, video_ids[1]);
    }

    #[tokio::test]
    async fn loop_first_selection() {
        let (pool, playlist_id, video_ids) = setup_with_videos(3).await;

        let vid = VideoSelector::select_next(&pool, playlist_id, PlaybackMode::Loop, None, &[])
            .await
            .unwrap()
            .expect("should select a video for first loop play");
        assert!(video_ids.contains(&vid));
    }

    #[tokio::test]
    async fn empty_playlist_returns_none() {
        let (pool, playlist_id, _) = setup_with_videos(0).await;

        let vid =
            VideoSelector::select_next(&pool, playlist_id, PlaybackMode::Continuous, None, &[])
                .await
                .unwrap();
        assert!(vid.is_none());
    }

    /// Helper: build a custom playlist with `count` items referencing the given
    /// (pre-normalized) video ids. Returns (pool, custom_playlist_id).
    async fn setup_custom_playlist_with_items(video_ids: &[i64]) -> (SqlitePool, i64) {
        let pool = db::create_memory_pool().await.unwrap();
        db::run_migrations(&pool).await.unwrap();

        // Seed a youtube playlist + videos so playlist_items FKs resolve.
        let yt = db::models::insert_playlist(&pool, "src", "https://yt.com/src")
            .await
            .unwrap();
        for (i, vid) in video_ids.iter().enumerate() {
            // Insert a video row with exactly the id we want (use a separate
            // INSERT with a chosen id since upsert_video auto-assigns).
            sqlx::query(
                "INSERT INTO videos (id, playlist_id, youtube_id, title, normalized, file_path, audio_file_path)
                 VALUES (?, ?, ?, ?, 1, ?, ?)",
            )
            .bind(*vid)
            .bind(yt.id)
            .bind(format!("yt_{i}"))
            .bind(format!("Song {i}"))
            .bind(format!("/cache/song_{i}_video.mp4"))
            .bind(format!("/cache/song_{i}_audio.flac"))
            .execute(&pool)
            .await
            .unwrap();
        }

        // Create a custom playlist (ytlive already exists, but make a fresh one
        // named "live-test" so the ytlive seed doesn't interfere).
        let custom_id: i64 = sqlx::query_scalar(
            "INSERT INTO playlists (name, youtube_url, ndi_output_name, playback_mode, is_active, kind)
             VALUES ('live-test', '', 'SP-live-test', 'continuous', 1, 'custom') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        for (pos, vid) in video_ids.iter().enumerate() {
            sqlx::query(
                "INSERT INTO playlist_items (playlist_id, video_id, position) VALUES (?, ?, ?)",
            )
            .bind(custom_id)
            .bind(*vid)
            .bind(pos as i64)
            .execute(&pool)
            .await
            .unwrap();
        }
        (pool, custom_id)
    }

    #[tokio::test]
    async fn custom_continuous_advances_then_wraps_to_start() {
        let (pool, custom_id) = setup_custom_playlist_with_items(&[10, 20, 30]).await;

        // First call: no current video → item at position 0 (10).
        let v1 = VideoSelector::select_next(&pool, custom_id, PlaybackMode::Continuous, None, &[])
            .await
            .unwrap();
        assert_eq!(v1, Some(10));

        let v2 =
            VideoSelector::select_next(&pool, custom_id, PlaybackMode::Continuous, Some(10), &[])
                .await
                .unwrap();
        assert_eq!(v2, Some(20));

        let v3 =
            VideoSelector::select_next(&pool, custom_id, PlaybackMode::Continuous, Some(20), &[])
                .await
                .unwrap();
        assert_eq!(v3, Some(30));

        // v21: past last position → WRAP to position 0. Pre-v21 this
        // returned None permanently and scene detection silently broke
        // on ytlive when its current_position reached MAX(position).
        let v4 =
            VideoSelector::select_next(&pool, custom_id, PlaybackMode::Continuous, Some(30), &[])
                .await
                .unwrap();
        assert_eq!(v4, Some(10), "past-end must wrap to first item");

        // And one more step to prove the wrap keeps rolling.
        let v5 =
            VideoSelector::select_next(&pool, custom_id, PlaybackMode::Continuous, Some(10), &[])
                .await
                .unwrap();
        assert_eq!(v5, Some(20));
    }

    #[tokio::test]
    async fn custom_single_does_not_auto_advance() {
        let (pool, custom_id) = setup_custom_playlist_with_items(&[10, 20, 30]).await;
        let v = VideoSelector::select_next(&pool, custom_id, PlaybackMode::Single, Some(10), &[])
            .await
            .unwrap();
        assert_eq!(v, None);
    }

    #[tokio::test]
    async fn custom_loop_returns_current_video() {
        let (pool, custom_id) = setup_custom_playlist_with_items(&[10, 20, 30]).await;
        let v = VideoSelector::select_next(&pool, custom_id, PlaybackMode::Loop, Some(20), &[])
            .await
            .unwrap();
        assert_eq!(v, Some(20));
    }

    #[tokio::test]
    async fn custom_empty_playlist_returns_none() {
        let (pool, custom_id) = setup_custom_playlist_with_items(&[]).await;
        let v = VideoSelector::select_next(&pool, custom_id, PlaybackMode::Continuous, None, &[])
            .await
            .unwrap();
        assert_eq!(v, None);
    }

    /// #229 follow-up: after a restart (no current song in memory) Loop plays
    /// the remembered song, never a random one. PP's yt90s, set to loop "We
    /// Raise", played another song after a restart (owner, 11.10.2026). Ten
    /// picks out of twenty songs: a random pick cannot pass by luck.
    #[tokio::test]
    async fn loop_after_a_restart_plays_the_remembered_song() {
        let (pool, playlist_id, video_ids) = setup_with_videos(20).await;
        crate::playlist::loop_memory::remember(&pool, playlist_id, video_ids[13])
            .await
            .unwrap();
        for _ in 0..10 {
            let vid = VideoSelector::select_next(&pool, playlist_id, PlaybackMode::Loop, None, &[])
                .await
                .unwrap();
            assert_eq!(vid, Some(video_ids[13]));
        }
        // A current song in memory still wins.
        let vid = VideoSelector::select_next(
            &pool,
            playlist_id,
            PlaybackMode::Loop,
            Some(video_ids[2]),
            &[],
        )
        .await
        .unwrap();
        assert_eq!(vid, Some(video_ids[2]));
    }

    /// A remembered song that can no longer play there (not downloaded any
    /// more) is not taken: Loop picks one as before.
    #[tokio::test]
    async fn loop_after_a_restart_with_a_song_that_cannot_play_picks_one() {
        let (pool, playlist_id, video_ids) = setup_with_videos(3).await;
        crate::playlist::loop_memory::remember(&pool, playlist_id, video_ids[1])
            .await
            .unwrap();
        sqlx::query("UPDATE videos SET normalized = 0 WHERE id = ?")
            .bind(video_ids[1])
            .execute(&pool)
            .await
            .unwrap();
        for _ in 0..10 {
            let vid = VideoSelector::select_next(&pool, playlist_id, PlaybackMode::Loop, None, &[])
                .await
                .unwrap()
                .expect("a song is picked");
            assert_ne!(vid, video_ids[1]);
        }
    }

    /// #261 bug: a play on ANOTHER playlist (ytlive's set list plays a song
    /// of its home playlist) is no play of the home rotation. The rotation's
    /// join ignored the play's playlist, so such a song stayed out of its
    /// home rotation for good: the home restart clears only its own plays.
    /// Ten picks with the other two played at home: only the ytlive song is
    /// left, so a pick out of all three cannot pass by luck.
    #[tokio::test]
    async fn a_play_on_another_playlist_keeps_the_song_in_its_home_rotation() {
        let (pool, home, ids) = setup_with_videos(3).await;
        let live: i64 = sqlx::query_scalar(
            "INSERT INTO playlists (name, youtube_url, kind) VALUES ('live', '', 'custom') \
             RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        db::models::record_play(&pool, live, ids[0]).await.unwrap();
        assert_eq!(
            models::get_unplayed_normalized_video_ids(&pool, home)
                .await
                .unwrap(),
            ids
        );
        db::models::record_play(&pool, home, ids[1]).await.unwrap();
        db::models::record_play(&pool, home, ids[2]).await.unwrap();
        for _ in 0..10 {
            let vid = VideoSelector::select_next(&pool, home, PlaybackMode::Continuous, None, &[])
                .await
                .unwrap();
            assert_eq!(
                vid,
                Some(ids[0]),
                "the song played on ytlive is unplayed here"
            );
        }
    }

    /// The same for a custom playlist, which played nothing in Loop after a
    /// restart.
    #[tokio::test]
    async fn custom_loop_after_a_restart_plays_the_remembered_song() {
        let (pool, custom_id) = setup_custom_playlist_with_items(&[10, 20, 30]).await;
        crate::playlist::loop_memory::remember(&pool, custom_id, 20)
            .await
            .unwrap();
        let v = VideoSelector::select_next(&pool, custom_id, PlaybackMode::Loop, None, &[])
            .await
            .unwrap();
        assert_eq!(v, Some(20));
    }

    /// #414: a start after crashes in a row leaves out the song that played,
    /// round the list from the item that was due; the only one plays again.
    #[tokio::test]
    async fn a_custom_playlist_starts_past_a_song_to_avoid() {
        let (pool, id) = setup_custom_playlist_with_items(&[10, 20, 30]).await;
        crate::playlist::loop_memory::remember(&pool, id, 30)
            .await
            .unwrap();
        for mode in [
            PlaybackMode::Continuous,
            PlaybackMode::Loop,
            PlaybackMode::Single,
        ] {
            for (avoid, position, video) in [
                (&[30][..], 0, 10),
                (&[30, 10], 1, 20),
                (&[30, 10, 20], 2, 30),
            ] {
                VideoSelector::set_current_position(&pool, id, 2)
                    .await
                    .unwrap();
                let pick = VideoSelector::select_next(&pool, id, mode, None, avoid).await;
                assert_eq!(pick.unwrap(), Some(video), "{mode:?} {avoid:?}");
                let at = VideoSelector::current_position(&pool, id).await.unwrap();
                assert_eq!(at, position, "the next song follows it");
            }
        }
        // Single still plays nothing by itself after a song of its own.
        let pick = VideoSelector::select_next(&pool, id, PlaybackMode::Single, Some(10), &[10]);
        assert_eq!(pick.await.unwrap(), None);
    }

    #[tokio::test]
    async fn loop_leaves_out_a_song_to_avoid_unless_it_is_the_only_one() {
        for (songs, same) in [(2, false), (1, true)] {
            let (pool, id, ids) = setup_with_videos(songs).await;
            crate::playlist::loop_memory::remember(&pool, id, ids[0])
                .await
                .unwrap();
            let pick = VideoSelector::select_next(&pool, id, PlaybackMode::Loop, None, &ids[..1]);
            assert_eq!(pick.await.unwrap() == Some(ids[0]), same, "{songs}");
        }
    }
}
