//! #362: a presentation's items are downloaded like any video and taken by
//! no song worker; a YouTube playlist's rows are untouched by that.

use sqlx::SqlitePool;

use crate::db::{create_memory_pool, run_migrations};

async fn pool() -> SqlitePool {
    let pool = create_memory_pool().await.unwrap();
    run_migrations(&pool).await.unwrap();
    for (id, kind) in [(1, "youtube"), (2, super::PRESENTATION_KIND)] {
        sqlx::query("INSERT INTO playlists (id, name, youtube_url, kind, is_active) VALUES (?, ?, '', ?, 1)")
            .bind(id)
            .bind(format!("p{id}"))
            .bind(kind)
            .execute(&pool)
            .await
            .unwrap();
    }
    pool
}

async fn video(pool: &SqlitePool, id: i64, playlist: i64, normalized: bool) {
    sqlx::query(
        "INSERT INTO videos (id, playlist_id, youtube_id, normalized, audio_file_path) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(playlist)
    .bind(format!("yt{id:09}"))
    .bind(normalized)
    .bind(normalized.then(|| format!("/a/{id}.flac")))
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_presentations_youtube_item_is_downloaded() {
    let pool = pool().await;
    video(&pool, 10, 2, false).await;
    let next = crate::downloader::fetch_next_unprocessed(&pool)
        .await
        .unwrap();
    assert_eq!(next.map(|v| v.id), Some(10));
}

#[tokio::test]
async fn no_song_worker_takes_a_presentations_item() {
    let pool = pool().await;
    video(&pool, 20, 2, true).await;
    assert!(
        crate::db::models_stems::get_next_video_for_stems(&pool)
            .await
            .unwrap()
            .is_none(),
        "stems skip the presentation"
    );
    assert_eq!(
        crate::db::models_stems::count_stems_progress(&pool)
            .await
            .unwrap()
            .0,
        0
    );
    let sql = format!(
        "SELECT COUNT(*) FROM videos v JOIN playlists p ON p.id = v.playlist_id WHERE {}",
        crate::lyrics::queue_sql::LYRICS_ELIGIBLE
    );
    let lyrics: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.as_str()))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(lyrics, 0, "lyrics skip the presentation");

    // The same row in a YouTube playlist is every worker's.
    video(&pool, 21, 1, true).await;
    assert_eq!(
        crate::db::models_stems::get_next_video_for_stems(&pool)
            .await
            .unwrap()
            .map(|j| j.video_id),
        Some(21)
    );
}

/// #362 ROZHODNUTÉ: a cut to a presentation's scene never starts an item
/// the operator did not tap — the selector picks nothing with nothing
/// tapped, and the tapped item itself after a tap (it starts again on the
/// wall), while a YouTube playlist with the same row picks it.
#[tokio::test]
async fn the_selector_never_starts_a_presentation_item() {
    use crate::playlist::selector::VideoSelector;
    use sp_core::playback::PlaybackMode;
    let pool = pool().await;
    video(&pool, 30, 2, true).await;
    video(&pool, 31, 1, true).await;
    for mode in [
        PlaybackMode::Single,
        PlaybackMode::Continuous,
        PlaybackMode::Loop,
    ] {
        let picked = VideoSelector::select_next(&pool, 2, mode, None, &[])
            .await
            .unwrap();
        assert_eq!(picked, None, "{mode:?}");
    }
    for mode in [PlaybackMode::Single, PlaybackMode::Continuous] {
        let again = VideoSelector::select_next(&pool, 2, mode, Some(30), &[30])
            .await
            .unwrap();
        assert_eq!(again, Some(30), "the tapped item, {mode:?}");
    }
    let youtube = VideoSelector::select_next(&pool, 1, PlaybackMode::Single, None, &[]).await;
    assert_eq!(youtube.unwrap(), Some(31));
}
