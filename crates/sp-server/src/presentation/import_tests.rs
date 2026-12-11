//! #362: a finished upload becomes an item — described by ffmpeg, made into
//! the cache layout, recorded once per file, its temps and upload gone.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use sqlx::SqlitePool;

use super::{ARTIST, Describe, DescribeRun, ImportError, import, photo_id, title_of, upload_id};
use crate::presentation::probe::MediaKind;
use crate::presentation::store::{create, items};
use crate::presentation::upload::Finished;
use crate::test_item::{TranscodeRun, Transcoder};

struct Says(&'static str);

impl Describe for Says {
    fn describe(&self, _input: &Path) -> DescribeRun<'_> {
        let text = self.0.to_string();
        Box::pin(async move { Ok(text) })
    }
}

/// Writes each run's output (its last argument); `fail` = the Nth run fails.
#[derive(Default)]
struct Fake {
    runs: Mutex<Vec<Vec<String>>>,
    fail: Option<usize>,
}

impl Transcoder for Fake {
    fn run(&self, args: Vec<OsString>) -> TranscodeRun<'_> {
        let args: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let n = {
            let mut runs = self.runs.lock().unwrap();
            runs.push(args.clone());
            runs.len()
        };
        let fail = self.fail == Some(n);
        Box::pin(async move {
            if fail {
                return Err("ffmpeg failed (exit 1): boom".to_string());
            }
            std::fs::write(args.last().unwrap(), b"made").map_err(|e| e.to_string())
        })
    }
}

const VIDEO: &str = "  Duration: 00:00:05.00, start: 0.0\n  Stream #0:0: Video: h264 (High), 1920x1080\n  Stream #0:1: Audio: aac, 48000 Hz";
const PNG: &str = "  Duration: N/A\n  Stream #0:0: Video: png, 1920x1080";

async fn rig() -> (tempfile::TempDir, SqlitePool, i64) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    let id = create(&pool, "p").await.unwrap();
    (dir, pool, id)
}

fn upload(dir: &Path, name: &str, bytes: &[u8]) -> Finished {
    let path = dir.join(format!("{name}.part"));
    std::fs::write(&path, bytes).unwrap();
    Finished {
        path,
        name: name.to_string(),
        size: bytes.len() as u64,
    }
}

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn the_id_and_the_title_of_an_upload() {
    assert_eq!(upload_id("0123456789abcdef"), "up012345678");
    assert_eq!(upload_id("0123456789abcdef").len(), 11);
    assert_eq!(photo_id("0123456789abcdef"), "uq012345678");
    assert_eq!(title_of("Úvod do kázne.mp4"), "Úvod do kázne");
    assert_eq!(title_of("a.b.mp3"), "a.b");
    assert_eq!(title_of(".mp4"), ".mp4");
    assert_eq!(title_of("noext"), "noext");
}

#[tokio::test]
async fn a_video_becomes_an_item_in_the_cache_layout() {
    let (dir, pool, id) = rig().await;
    let cache = dir.path().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let up = upload(dir.path(), "Klip.mp4", b"video bytes");
    let fake = Fake::default();
    let done = import(&pool, &cache, id, &up, &Says(VIDEO), &fake, 9)
        .await
        .unwrap();
    assert_eq!(done.kind, MediaKind::Video);
    assert!(!up.path.exists(), "the upload is gone");
    let runs = fake.runs.lock().unwrap().clone();
    assert_eq!(runs.len(), 2);
    assert!(
        runs[0].contains(&"copy".to_string()),
        "an H.264 video is copied"
    );
    assert!(
        runs[1].contains(&"0:a:0".to_string()),
        "its own sound is taken"
    );
    let (video, audio, ms, normalized, yt): (String, String, i64, bool, String) = sqlx::query_as(
        "SELECT file_path, audio_file_path, duration_ms, normalized, youtube_id FROM videos WHERE id = ?",
    )
    .bind(done.video_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(normalized);
    assert_eq!(ms, 5000);
    assert!(yt.starts_with("up") && yt.len() == 11);
    assert!(
        video.ends_with("_video.mp4") && video.contains(ARTIST),
        "{video}"
    );
    assert!(audio.ends_with("_audio.flac"), "{audio}");
    assert_eq!(std::fs::read(&video).unwrap(), b"made");
    assert_eq!(
        files(&cache).len(),
        2,
        "no temp is left: {:?}",
        files(&cache)
    );
    let all = items(&pool, id).await.unwrap();
    assert_eq!(
        (
            all[0].title.as_str(),
            all[0].source_name.as_str(),
            all[0].kind.as_str()
        ),
        ("Klip", "Klip.mp4", "video")
    );
}

#[tokio::test]
async fn the_same_file_twice_is_one_video_and_two_items() {
    let (dir, pool, id) = rig().await;
    let fake = Fake::default();
    let a = upload(dir.path(), "a.png", b"same");
    let first = import(&pool, dir.path(), id, &a, &Says(PNG), &fake, 1)
        .await
        .unwrap();
    let b = upload(dir.path(), "b.png", b"same");
    let second = import(&pool, dir.path(), id, &b, &Says(PNG), &fake, 2)
        .await
        .unwrap();
    assert_eq!(first.video_id, second.video_id);
    assert_ne!(first.item_id, second.item_id);
    assert_eq!(fake.runs.lock().unwrap().len(), 2, "made once");
    let ms: i64 = sqlx::query_scalar("SELECT duration_ms FROM videos WHERE id = ?")
        .bind(first.video_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        ms, 1_000,
        "an image is its one-picture clip's length (#378)"
    );
    assert_eq!(items(&pool, id).await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_failed_run_records_nothing_and_leaves_no_file() {
    let (dir, pool, id) = rig().await;
    let cache: PathBuf = dir.path().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let up = upload(dir.path(), "x.mp4", b"v");
    let fake = Fake {
        fail: Some(2),
        ..Fake::default()
    };
    let err = import(&pool, &cache, id, &up, &Says(VIDEO), &fake, 1)
        .await
        .unwrap_err();
    assert!(matches!(err, ImportError::Transcode(_)), "{err}");
    assert!(files(&cache).is_empty(), "{:?}", files(&cache));
    assert!(!up.path.exists());
    assert!(items(&pool, id).await.unwrap().is_empty());
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM videos")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn a_file_ffmpeg_cannot_read_is_refused() {
    let (dir, pool, id) = rig().await;
    let up = upload(dir.path(), "notes.txt", b"text");
    let fake = Fake::default();
    let err = import(
        &pool,
        dir.path(),
        id,
        &up,
        &Says("Error opening input"),
        &fake,
        1,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ImportError::Unsupported));
    assert!(fake.runs.lock().unwrap().is_empty());
    assert!(!up.path.exists());
}

/// The same file in another presentation under the same title takes the
/// pair already made (it may be playing) and runs no ffmpeg; with only one
/// of the two files there, both are made again.
#[tokio::test]
async fn a_pair_already_made_is_taken_and_a_half_pair_is_made_again() {
    let (dir, pool, a) = rig().await;
    let b = create(&pool, "p2").await.unwrap();
    let c = create(&pool, "p3").await.unwrap();
    let cache = dir.path().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let fake = Fake::default();
    let first = upload(dir.path(), "Klip.mp4", b"same video");
    let made = import(&pool, &cache, a, &first, &Says(VIDEO), &fake, 1)
        .await
        .unwrap();
    assert_eq!(fake.runs.lock().unwrap().len(), 2);
    let again = upload(dir.path(), "Klip.mp4", b"same video");
    let taken = import(&pool, &cache, b, &again, &Says(VIDEO), &fake, 2)
        .await
        .unwrap();
    assert_eq!(
        fake.runs.lock().unwrap().len(),
        2,
        "no ffmpeg for a pair already made"
    );
    assert_ne!(
        taken.video_id, made.video_id,
        "presentation B has its own row"
    );
    let audio: String = sqlx::query_scalar("SELECT audio_file_path FROM videos WHERE id = ?")
        .bind(made.video_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    std::fs::remove_file(&audio).unwrap();
    let third = upload(dir.path(), "Klip.mp4", b"same video");
    import(&pool, &cache, c, &third, &Says(VIDEO), &fake, 3)
        .await
        .unwrap();
    assert_eq!(
        fake.runs.lock().unwrap().len(),
        4,
        "a half pair is made again"
    );
}

/// ffmpeg that exits 0 with no picture written is a failed import.
#[tokio::test]
async fn a_made_video_with_no_picture_is_a_failed_import() {
    struct Empty;
    impl Describe for Empty {
        fn describe(&self, input: &Path) -> DescribeRun<'_> {
            let made = input.to_string_lossy().contains(".importing-video");
            Box::pin(async move {
                Ok(if made {
                    "Input #0, mov, from 'x':\n".to_string()
                } else {
                    PNG.to_string()
                })
            })
        }
    }
    let (dir, pool, id) = rig().await;
    let up = upload(dir.path(), "a.png", b"png");
    let err = import(&pool, dir.path(), id, &up, &Empty, &Fake::default(), 1)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ImportError::Transcode(t) if t.contains("no picture")),
        "{err}"
    );
    assert!(items(&pool, id).await.unwrap().is_empty());
}

/// A pair already in the cache whose video has no picture (made by a build
/// before the read-back) is made again, never taken.
#[tokio::test]
async fn a_pair_with_no_picture_is_made_again() {
    struct NoPictureInCache;
    impl Describe for NoPictureInCache {
        fn describe(&self, input: &Path) -> DescribeRun<'_> {
            let cached = input.to_string_lossy().ends_with("_video.mp4");
            Box::pin(async move {
                Ok(if cached {
                    String::new()
                } else {
                    VIDEO.to_string()
                })
            })
        }
    }
    let (dir, pool, a) = rig().await;
    let b = create(&pool, "p2").await.unwrap();
    let cache = dir.path().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let fake = Fake::default();
    let first = upload(dir.path(), "Klip.mp4", b"same video");
    import(&pool, &cache, a, &first, &Says(VIDEO), &fake, 1)
        .await
        .unwrap();
    let again = upload(dir.path(), "Klip.mp4", b"same video");
    import(&pool, &cache, b, &again, &NoPictureInCache, &fake, 2)
        .await
        .unwrap();
    assert_eq!(
        fake.runs.lock().unwrap().len(),
        4,
        "the broken pair is made again"
    );
}

/// #378 (11.12.2026): a photo's pair made by the conversion before #378
/// (a 2 h still under the `up` id) is never taken for a new upload of the
/// same photo: the owner deleted a presentation, sent the same 33 photos
/// again, and got the old 2 h stills back from the cache (kept 7 days).
#[tokio::test]
async fn a_photo_never_takes_a_pair_of_the_older_conversion() {
    let (dir, pool, a) = rig().await;
    let cache = dir.path().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let bytes = b"same photo";
    let sha = crate::test_item::hex(&<sha2::Sha256 as sha2::Digest>::digest(bytes));
    let old = upload_id(&sha);
    // The older conversion's pair, as it lies in the cache.
    std::fs::write(
        cache.join(crate::downloader::cache::video_filename(
            "1", ARTIST, &old, false,
        )),
        b"2 h still",
    )
    .unwrap();
    std::fs::write(
        cache.join(crate::downloader::cache::audio_filename(
            "1", ARTIST, &old, false,
        )),
        b"2 h silence",
    )
    .unwrap();
    let fake = Fake::default();
    let photo = upload(dir.path(), "1.jpg", bytes);
    import(&pool, &cache, a, &photo, &Says(PNG), &fake, 1)
        .await
        .unwrap();
    assert_eq!(
        fake.runs.lock().unwrap().len(),
        2,
        "the photo is made anew, never the older pair taken"
    );
}
