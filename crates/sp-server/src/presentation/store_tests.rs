//! #362: presentations and their items in the store.

use sqlx::SqlitePool;

use super::{add_item, create, is_presentation, items, list, remove, rename, reorder, scene_label};
use crate::db::{create_memory_pool, run_migrations};

async fn pool() -> SqlitePool {
    let pool = create_memory_pool().await.unwrap();
    run_migrations(&pool).await.unwrap();
    pool
}

async fn video(pool: &SqlitePool, playlist: i64, yt: &str, normalized: bool) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO videos (playlist_id, youtube_id, normalized, duration_ms) \
         VALUES (?, ?, ?, 4000) RETURNING id",
    )
    .bind(playlist)
    .bind(yt)
    .bind(normalized)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn titles(pool: &SqlitePool, id: i64) -> Vec<(i64, String)> {
    items(pool, id)
        .await
        .unwrap()
        .into_iter()
        .map(|i| (i.position, i.title))
        .collect()
}

#[tokio::test]
async fn a_presentation_is_an_active_single_playlist_with_its_scene_label() {
    let pool = pool().await;
    let id = create(&pool, "Kázeň 14.12.").await.unwrap();
    let row: (String, String, String, bool, String) = sqlx::query_as(
        "SELECT name, kind, playback_mode, is_active, ndi_output_name FROM playlists WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        row,
        (
            "Kázeň 14.12.".to_string(),
            "presentation".to_string(),
            "single".to_string(),
            true,
            format!("SP-pres{id}")
        )
    );
    assert_eq!(scene_label(7), "SP-pres7");
    assert!(is_presentation(&pool, id).await.unwrap());
    assert!(!is_presentation(&pool, id + 1).await.unwrap());
    sqlx::query("INSERT INTO playlists (id, name, youtube_url) VALUES (500, 'ytfast', 'u')")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        !is_presentation(&pool, 500).await.unwrap(),
        "a YouTube playlist is none"
    );
    let all = list(&pool).await.unwrap();
    assert_eq!(all.len(), 1, "only presentations are listed");
    assert_eq!((all[0].id, all[0].items), (id, 0));
}

#[tokio::test]
async fn items_go_last_move_and_close_their_gap() {
    let pool = pool().await;
    let id = create(&pool, "p").await.unwrap();
    let mut item_ids = Vec::new();
    for (n, kind) in [(0, "image"), (1, "video"), (2, "audio")] {
        let v = video(&pool, id, &format!("up{n}"), n != 1).await;
        item_ids.push(
            add_item(&pool, id, v, kind, &format!("t{n}"), "f", 1)
                .await
                .unwrap(),
        );
    }
    assert_eq!(
        titles(&pool, id).await,
        [
            (0, "t0".to_string()),
            (1, "t1".to_string()),
            (2, "t2".to_string())
        ]
    );
    let all = items(&pool, id).await.unwrap();
    assert_eq!(all[1].kind, "video");
    assert!(!all[1].ready && all[0].ready, "ready = its files are made");
    assert_eq!(all[0].duration_ms, Some(4000));
    assert_eq!(list(&pool).await.unwrap()[0].items, 3);

    assert!(
        reorder(&pool, id, &[item_ids[2], item_ids[0], item_ids[1]])
            .await
            .unwrap()
    );
    assert_eq!(
        titles(&pool, id).await,
        [
            (0, "t2".to_string()),
            (1, "t0".to_string()),
            (2, "t1".to_string())
        ]
    );
    assert!(
        !reorder(&pool, id, &[item_ids[2], item_ids[0]])
            .await
            .unwrap(),
        "one missing"
    );
    assert!(
        !reorder(&pool, id, &[item_ids[2], item_ids[0], item_ids[0]])
            .await
            .unwrap(),
        "one twice"
    );
    assert_eq!(
        titles(&pool, id).await[0].1,
        "t2",
        "a refused order wrote nothing"
    );

    assert!(rename(&pool, id, item_ids[0], "Úvod").await.unwrap());
    assert!(
        !rename(&pool, id + 1, item_ids[0], "x").await.unwrap(),
        "another presentation's"
    );

    assert!(remove(&pool, id, item_ids[0]).await.unwrap());
    assert_eq!(
        titles(&pool, id).await,
        [(0, "t2".to_string()), (1, "t1".to_string())]
    );
    let videos: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM videos WHERE playlist_id = ?")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(videos, 2, "the item's video row went with it");
    assert!(!remove(&pool, id, item_ids[0]).await.unwrap());
}

/// The same file or YouTube video added twice is ONE video row and two
/// items: removing one item keeps the other and its video; removing the last
/// one takes the video too.
#[tokio::test]
async fn removing_one_of_two_items_on_one_video_keeps_the_other() {
    let pool = pool().await;
    let id = create(&pool, "s").await.unwrap();
    let v = video(&pool, id, "upshared01", true).await;
    let a = add_item(&pool, id, v, "image", "a", "a.png", 1)
        .await
        .unwrap();
    let b = add_item(&pool, id, v, "image", "b", "b.png", 2)
        .await
        .unwrap();
    assert!(remove(&pool, id, a).await.unwrap());
    assert_eq!(titles(&pool, id).await, [(0, "b".to_string())]);
    let videos = || async {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM videos WHERE id = ?")
            .bind(v)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert_eq!(videos().await, 1, "the other item still plays it");
    assert!(remove(&pool, id, b).await.unwrap());
    assert_eq!(videos().await, 0, "the last item takes its video");
}

/// #415: a web page item is no file for anything that opens or downloads
/// one, also when its row wrongly reads as made; a file item beside it is.
#[tokio::test]
async fn nothing_opens_a_web_page_as_a_file() {
    use super::{add_web_page, is_web_page, part_of};
    use crate::db::models::get_song_paths;
    use sp_core::web_page::WebPage;

    let pool = pool().await;
    let id = create(&pool, "w").await.unwrap();
    let page = WebPage {
        url: "https://a.sk/".to_string(),
        ..WebPage::default()
    };
    let (item, web) = add_web_page(&pool, id, "A", &page, 1).await.unwrap();
    assert!(is_web_page(&pool, web).await.unwrap());
    assert!(!is_web_page(&pool, web + 1).await.unwrap(), "no such row");
    let next = || async {
        let next = crate::downloader::fetch_next_unprocessed(&pool).await;
        next.unwrap().map(|v| v.id)
    };
    assert_eq!(next().await, None, "a page is not downloaded");
    let clip = video(&pool, id, "dQw4w9WgXcQ", false).await;
    add_item(&pool, id, clip, "youtube", "c", "", 2)
        .await
        .unwrap();
    assert!(!is_web_page(&pool, clip).await.unwrap());
    assert_eq!(next().await, Some(clip), "a YouTube item is");

    sqlx::query("UPDATE videos SET normalized = 1, file_path = 'v', audio_file_path = 'a'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(get_song_paths(&pool, web).await.unwrap(), None);
    let paths = Some(("v".to_string(), "a".to_string()));
    assert_eq!(get_song_paths(&pool, clip).await.unwrap(), paths);
    let read = items(&pool, id).await.unwrap();
    assert!(!read[0].ready && read[1].ready);

    // It stands like a photo, under its own item id.
    let part = part_of(&pool, id, web, None).await.unwrap().unwrap();
    assert!(part.still);
    assert_eq!(part.item, Some(item));
    assert_eq!(
        part.trim.end_ms,
        Some(crate::presentation::convert::STILL_MS)
    );
}

/// A page's id is never used again: the page host keeps loaded pages by it.
#[tokio::test]
async fn a_removed_pages_id_does_not_come_back() {
    let pool = pool().await;
    let id = create(&pool, "w").await.unwrap();
    let page = sp_core::web_page::WebPage::default();
    let ids = || async {
        sqlx::query_scalar::<_, i64>("SELECT id FROM web_pages")
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    let (item, _) = super::add_web_page(&pool, id, "A", &page, 1).await.unwrap();
    assert_eq!(ids().await, [1]);
    assert!(remove(&pool, id, item).await.unwrap());
    assert_eq!(ids().await, [0_i64; 0]);
    super::add_web_page(&pool, id, "B", &page, 1).await.unwrap();
    assert_eq!(ids().await, [2]);
}
