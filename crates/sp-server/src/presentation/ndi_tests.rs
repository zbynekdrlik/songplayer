//! #415: an NDI input as an item in the store.

use sp_core::ndi_item::{NdiItem, VbanSound};
use sp_core::web_page::WebPage;
use sqlx::SqlitePool;

use super::{add_ndi, ndi_input, set_ndi};
use crate::db::models::get_song_paths;
use crate::db::{create_memory_pool, run_migrations};
use crate::presentation::slideshow::item_after;
use crate::presentation::store::{add_web_page, create, is_web_page, items, part_of, remove};

async fn pool() -> SqlitePool {
    let pool = create_memory_pool().await.unwrap();
    run_migrations(&pool).await.unwrap();
    pool
}

/// Each setting its own value, so none can be read for another.
fn alex() -> NdiItem {
    NdiItem {
        source: "ALEX (OBS)".to_string(),
        crop_left: 1,
        crop_top: 2,
        crop_right: 3,
        crop_bottom: 4,
        gain_db: -5.5,
        vban: Some(VbanSound {
            stream: "cg-resolume".to_string(),
            from: "10.77.9.212".to_string(),
            port: 6_982,
        }),
        dante: false,
    }
}

async fn inputs(pool: &SqlitePool) -> i64 {
    let count = sqlx::query_scalar("SELECT COUNT(*) FROM ndi_inputs");
    count.fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn an_ndi_input_is_an_item_with_its_settings() {
    let pool = pool().await;
    let id = create(&pool, "n").await.unwrap();
    let page = WebPage::default();
    let (web, web_video) = add_web_page(&pool, id, "W", &page, 1).await.unwrap();
    let (item, video) = add_ndi(&pool, id, "Alex", &alex(), 1).await.unwrap();

    let read = items(&pool, id).await.unwrap();
    assert_eq!((read[0].id, read[0].ndi_input.clone()), (web, None));
    let ndi = &read[1];
    assert_eq!((ndi.id, ndi.video_id), (item, video));
    assert_eq!((ndi.kind.as_str(), ndi.title.as_str()), ("ndi", "Alex"));
    assert_eq!((&ndi.web_page, &ndi.ndi_input), (&None, &Some(alex())));
    assert!(ndi.ready, "there is nothing to wait for");
    assert_eq!(ndi_input(&pool, video).await.unwrap(), Some(alex()));
    assert_eq!(ndi_input(&pool, web_video).await.unwrap(), None);
    assert!(!is_web_page(&pool, video).await.unwrap());

    // Changed; a page or another presentation's item is not.
    let other = NdiItem {
        source: "PPT (x)".to_string(),
        crop_left: 10,
        crop_top: 20,
        crop_right: 30,
        crop_bottom: 40,
        gain_db: 6.0,
        vban: None,
        dante: true,
    };
    assert!(!set_ndi(&pool, id, web, &other).await.unwrap());
    assert!(!set_ndi(&pool, id + 1, item, &other).await.unwrap());
    assert_eq!(ndi_input(&pool, video).await.unwrap(), Some(alex()));
    assert!(set_ndi(&pool, id, item, &other).await.unwrap());
    assert_eq!(ndi_input(&pool, video).await.unwrap(), Some(other));
    assert!(set_ndi(&pool, id, item, &alex()).await.unwrap());
    assert_eq!(ndi_input(&pool, video).await.unwrap(), Some(alex()));
}

#[tokio::test]
async fn nothing_opens_an_ndi_input_as_a_file_and_it_stands() {
    let pool = pool().await;
    let id = create(&pool, "n").await.unwrap();
    let (item, video) = add_ndi(&pool, id, "A", &alex(), 1).await.unwrap();
    let next = crate::downloader::fetch_next_unprocessed(&pool).await;
    assert!(next.unwrap().is_none(), "it is not downloaded");
    sqlx::query("UPDATE videos SET normalized = 1, file_path = 'v', audio_file_path = 'a'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(get_song_paths(&pool, video).await.unwrap(), None);

    let part = part_of(&pool, id, video, None).await.unwrap().unwrap();
    assert!(part.still);
    assert_eq!(part.item, Some(item));
}

#[tokio::test]
async fn the_slideshow_goes_to_an_ndi_input() {
    let pool = pool().await;
    let id = create(&pool, "n").await.unwrap();
    let first = add_ndi(&pool, id, "A", &alex(), 1).await.unwrap();
    let second = add_ndi(&pool, id, "B", &alex(), 1).await.unwrap();
    let after = item_after(&pool, id, first.0, false).await.unwrap();
    assert_eq!(after, Some(second));
}

#[tokio::test]
async fn a_removed_item_takes_its_settings() {
    let pool = pool().await;
    let id = create(&pool, "n").await.unwrap();
    let (item, _) = add_ndi(&pool, id, "A", &alex(), 1).await.unwrap();
    let kept = add_ndi(&pool, id, "B", &alex(), 1).await.unwrap();
    assert!(remove(&pool, id, item).await.unwrap());
    assert_eq!(inputs(&pool).await, 1);
    assert_eq!(ndi_input(&pool, kept.1).await.unwrap(), Some(alex()));
    let gone = crate::db::models_set_list::delete_playlist(&pool, id).await;
    assert!(gone.unwrap());
    assert_eq!(inputs(&pool).await, 0);
}
