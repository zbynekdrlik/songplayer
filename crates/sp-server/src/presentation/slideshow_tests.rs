//! #378: the slideshow in the store, and the part a play takes with it.

use sp_core::presentation_slideshow::Slideshow;
use sp_core::presentation_trim::{Part, Trim};
use sqlx::SqlitePool;

use super::{get, item_after, next_after, set};
use crate::db::{create_memory_pool, run_migrations};
use crate::presentation::store::{add_item, create, part_of, remove};

async fn pool() -> SqlitePool {
    let pool = create_memory_pool().await.unwrap();
    run_migrations(&pool).await.unwrap();
    pool
}

async fn video(pool: &SqlitePool, playlist: i64, yt: &str, normalized: bool) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO videos (playlist_id, youtube_id, normalized) VALUES (?, ?, ?) RETURNING id",
    )
    .bind(playlist)
    .bind(yt)
    .bind(normalized)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// A presentation with `kinds` items, each its own made file: (id, [(item,
/// video)]).
async fn presentation(pool: &SqlitePool, kinds: &[&str]) -> (i64, Vec<(i64, i64)>) {
    let id = create(pool, "fotky afrika").await.unwrap();
    let mut items = vec![];
    for (n, kind) in kinds.iter().enumerate() {
        let v = video(pool, id, &format!("up{n}"), true).await;
        let item = add_item(pool, id, v, kind, "t", "f", 1).await.unwrap();
        items.push((item, v));
    }
    (id, items)
}

fn on(looped: bool) -> Slideshow {
    Slideshow {
        on: true,
        slide_ms: 5_000,
        fade_ms: 1_000,
        looped,
    }
}

#[tokio::test]
async fn a_presentation_starts_with_the_slideshow_off_and_keeps_what_is_set() {
    let pool = pool().await;
    let (id, _) = presentation(&pool, &[]).await;
    assert_eq!(get(&pool, id).await.unwrap(), Some(Slideshow::default()));
    let show = Slideshow {
        on: true,
        slide_ms: 3_000,
        fade_ms: 500,
        looped: true,
    };
    assert!(set(&pool, id, show).await.unwrap());
    assert_eq!(get(&pool, id).await.unwrap(), Some(show));
    // Not a presentation: nothing read, nothing written.
    sqlx::query("INSERT INTO playlists (id, name, youtube_url) VALUES (500, 'ytfast', 'u')")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(get(&pool, 500).await.unwrap(), None);
    assert!(!set(&pool, 500, show).await.unwrap());
    assert!(!set(&pool, id + 999, show).await.unwrap());
}

#[tokio::test]
async fn the_next_item_follows_the_order_and_wraps_only_in_a_loop() {
    let pool = pool().await;
    let (id, it) = presentation(&pool, &["image", "video", "image"]).await;
    assert_eq!(next_after(&pool, id, it[0].0).await.unwrap(), None, "off");
    set(&pool, id, on(false)).await.unwrap();
    assert_eq!(next_after(&pool, id, it[0].0).await.unwrap(), Some(it[1]));
    assert_eq!(next_after(&pool, id, it[1].0).await.unwrap(), Some(it[2]));
    assert_eq!(
        next_after(&pool, id, it[2].0).await.unwrap(),
        None,
        "the end"
    );
    set(&pool, id, on(true)).await.unwrap();
    assert_eq!(next_after(&pool, id, it[2].0).await.unwrap(), Some(it[0]));
    // An item removed while it played: nothing follows it.
    assert!(remove(&pool, id, it[1].0).await.unwrap());
    assert_eq!(next_after(&pool, id, it[1].0).await.unwrap(), None);
    assert_eq!(next_after(&pool, id, it[0].0).await.unwrap(), Some(it[2]));
}

/// #414: the item after one, whatever the slideshow is set to.
#[tokio::test]
async fn an_item_after_another_needs_no_slideshow() {
    let pool = pool().await;
    let (id, it) = presentation(&pool, &["image", "video"]).await;
    let after = |n: usize, looped| item_after(&pool, id, it[n].0, looped);
    assert_eq!(after(0, false).await.unwrap(), Some(it[1]));
    assert_eq!(after(1, false).await.unwrap(), None);
    assert_eq!(after(1, true).await.unwrap(), Some(it[0]));
}

#[tokio::test]
async fn an_item_not_made_yet_is_passed_over() {
    let pool = pool().await;
    let (id, it) = presentation(&pool, &["image", "youtube", "image"]).await;
    sqlx::query("UPDATE videos SET normalized = 0 WHERE id = ?")
        .bind(it[1].1)
        .execute(&pool)
        .await
        .unwrap();
    set(&pool, id, on(true)).await.unwrap();
    assert_eq!(next_after(&pool, id, it[0].0).await.unwrap(), Some(it[2]));
    // Its own place still counts once it ended (made since it started).
    assert_eq!(next_after(&pool, id, it[1].0).await.unwrap(), Some(it[2]));
}

/// A photo stands 2 h with the slideshow off, the slide time with it on; on,
/// every item crossfades in by the slideshow's fade; the item is named.
#[tokio::test]
async fn a_play_takes_the_slideshow_s_hold_and_crossfade() {
    let pool = pool().await;
    let (id, it) = presentation(&pool, &["image", "video"]).await;
    let photo = |end_ms, item, xfade_ms| Part {
        trim: Trim {
            start_ms: None,
            end_ms: Some(end_ms),
        },
        fade_ms: 0,
        still: true,
        item: Some(item),
        xfade_ms,
        hold_end: false,
        // #388: a photo is placed whole on every target.
        place: sp_core::fit::Place::Fit,
    };
    let part = |n: usize| part_of(&pool, id, it[n].1, Some(it[n].0));
    // #392: off, a tap still crossfades by the presentation's fade (the
    // stored default, 1 s): only the photo's hold depends on auto advance.
    assert_eq!(
        part(0).await.unwrap(),
        Some(photo(7_200_000, it[0].0, 1_000))
    );
    set(&pool, id, on(true)).await.unwrap();
    assert_eq!(part(0).await.unwrap(), Some(photo(5_000, it[0].0, 1_000)));
    let video = part(1).await.unwrap().unwrap();
    assert_eq!(
        (
            video.trim,
            video.fade_ms,
            video.still,
            video.item,
            video.xfade_ms
        ),
        (Trim::default(), 1_000, false, Some(it[1].0), 1_000),
        "a video plays to its end, crossfaded in"
    );
    // No item named: the first item of that video.
    let first = part_of(&pool, id, it[0].1, None).await.unwrap().unwrap();
    assert_eq!(first.item, Some(it[0].0));
}
