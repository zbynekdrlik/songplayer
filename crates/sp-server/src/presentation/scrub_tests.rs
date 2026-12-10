//! #380: the seek bar's pictures.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use sqlx::SqlitePool;

use super::{Maker, Strip, exact_args, picture_at, strip, strip_args};
use crate::downloader::cache::SONG_FILES;
use crate::test_item::{TranscodeRun, Transcoder};

/// Writes `bytes` to the output (the last argument) and notes each run, and
/// whether the song files were held meanwhile.
struct Fake {
    bytes: &'static [u8],
    runs: Mutex<Vec<String>>,
    held: AtomicBool,
}

impl Fake {
    fn new(bytes: &'static [u8]) -> Self {
        Self {
            bytes,
            runs: Mutex::default(),
            held: AtomicBool::new(true),
        }
    }
    fn runs(&self) -> Vec<String> {
        std::mem::take(&mut *self.runs.lock().unwrap())
    }
}

impl Transcoder for Fake {
    fn run(&self, args: Vec<OsString>) -> TranscodeRun<'_> {
        Box::pin(async move {
            if SONG_FILES.try_lock().is_ok() {
                self.held.store(false, Ordering::SeqCst);
            }
            let out = PathBuf::from(args.last().unwrap());
            self.runs.lock().unwrap().push(text(&args));
            if !self.bytes.is_empty() {
                std::fs::write(out, self.bytes).unwrap();
            }
            Ok(())
        })
    }
}

fn text(args: &[OsString]) -> String {
    let all: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
    all.join(" ")
}

/// A pool, a cache dir, and one song `abcdefghijk` whose audio lasts 4 s.
async fn rig() -> (SqlitePool, tempfile::TempDir, i64) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    let audio = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sp-decoder/tests/fixtures/silent_4s.flac"
    );
    sqlx::query("INSERT INTO playlists (id, name, youtube_url) VALUES (7, 'p', 'u')")
        .execute(&pool)
        .await
        .unwrap();
    let id = sqlx::query_scalar(
        "INSERT INTO videos (playlist_id, youtube_id, normalized, file_path, audio_file_path) \
         VALUES (7, 'abcdefghijk', 1, 'v.mp4', ?) RETURNING id",
    )
    .bind(audio)
    .fetch_one(&pool)
    .await
    .unwrap();
    (pool, dir, id)
}

fn maker<'a>(pool: &'a SqlitePool, dir: &'a Path, ffmpeg: &'a Fake) -> Maker<'a> {
    Maker {
        pool,
        cache_dir: dir,
        transcoder: ffmpeg,
        has_memory: &|| true,
    }
}

fn names(dir: &Path) -> Vec<String> {
    let name = |e: std::io::Result<std::fs::DirEntry>| e.unwrap().file_name().into_string();
    let mut all: Vec<_> = std::fs::read_dir(dir).unwrap().map(name).collect();
    all.sort();
    all.into_iter().map(|n| n.unwrap()).collect()
}

#[tokio::test]
async fn a_strip_is_made_once_at_the_audio_s_length_and_kept() {
    let (pool, dir, id) = rig().await;
    let ffmpeg = Fake::new(b"jpeg");
    let m = maker(&pool, dir.path(), &ffmpeg);
    let made = Strip {
        jpeg: b"jpeg".to_vec(),
        made: true,
    };
    assert_eq!(strip(&m, id, 9).await.unwrap(), Some(made));
    let runs = ffmpeg.runs();
    assert_eq!(runs.len(), 1);
    // The middles of the last ten hundredths of 4 s.
    for at in ["3.620", "3.660", "3.980"] {
        assert!(runs[0].contains(&format!("-ss {at} -i v.mp4")), "{runs:?}");
    }
    assert!(ffmpeg.held.load(Ordering::SeqCst), "no rename meanwhile");
    assert_eq!(names(dir.path()), ["abcdefghijk_scrub_9.jpg"]);

    let kept = Strip {
        jpeg: b"jpeg".to_vec(),
        made: false,
    };
    assert_eq!(strip(&m, id, 9).await.unwrap(), Some(kept));
    assert!(ffmpeg.runs().is_empty(), "kept");
    assert_eq!(strip(&m, id, 10).await.unwrap(), None, "no such strip");
    assert_eq!(strip(&m, id + 1, 0).await.unwrap(), None, "no such video");
    assert!(ffmpeg.runs().is_empty());
}

#[tokio::test]
async fn two_asks_for_one_strip_run_ffmpeg_once() {
    let (pool, dir, id) = rig().await;
    let ffmpeg = Fake::new(b"jpeg");
    let m = maker(&pool, dir.path(), &ffmpeg);
    let (a, b) = {
        let first = super::thumb::MAKING.lock().await;
        let both = async { tokio::join!(strip(&m, id, 3), strip(&m, id, 3)) };
        let free = async {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            drop(first);
        };
        tokio::join!(both, free).0
    };
    assert!(a.unwrap().is_some() && b.unwrap().is_some());
    assert_eq!(ffmpeg.runs().len(), 1);
}

#[tokio::test]
async fn an_exact_picture_is_not_kept() {
    let (pool, dir, id) = rig().await;
    let ffmpeg = Fake::new(b"one");
    let m = maker(&pool, dir.path(), &ffmpeg);
    assert_eq!(picture_at(&m, id, 2_050).await.unwrap().unwrap(), b"one");
    assert!(ffmpeg.runs()[0].contains("-ss 2.050 "));
    assert!(ffmpeg.held.load(Ordering::SeqCst));
    assert!(names(dir.path()).is_empty());
    assert_eq!(picture_at(&m, id + 1, 0).await.unwrap(), None);
}

#[tokio::test]
async fn with_too_little_memory_no_ffmpeg_runs_and_there_is_no_picture() {
    let (pool, dir, id) = rig().await;
    let ffmpeg = Fake::new(b"jpeg");
    let m = Maker {
        has_memory: &|| false,
        ..maker(&pool, dir.path(), &ffmpeg)
    };
    assert_eq!(strip(&m, id, 0).await.unwrap(), None);
    assert_eq!(picture_at(&m, id, 0).await.unwrap(), None);
    assert!(ffmpeg.runs().is_empty());
}

/// A rename in progress keeps the files: no ffmpeg opens them meanwhile.
#[tokio::test]
async fn a_picture_waits_for_the_song_files() {
    let (pool, dir, id) = rig().await;
    let ffmpeg = Fake::new(b"jpeg");
    let m = maker(&pool, dir.path(), &ffmpeg);
    for exact in [false, true] {
        let held = SONG_FILES.lock().await;
        let make = async {
            match exact {
                false => strip(&m, id, 0).await.map(|s| s.map(|s| s.jpeg)),
                true => picture_at(&m, id, 0).await,
            }
        };
        let rename = async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            assert!(ffmpeg.runs().is_empty(), "exact: {exact}");
            drop(held);
        };
        let (made, ()) = tokio::join!(make, rename);
        assert!(made.unwrap().is_some());
        assert_eq!(ffmpeg.runs().len(), 1);
    }
}

/// A place before the file's first picture (it may not start at 0).
#[tokio::test]
async fn before_the_first_picture_the_first_one_is_taken() {
    let (pool, dir, id) = rig().await;
    let ffmpeg = Fake::new(b"");
    let m = maker(&pool, dir.path(), &ffmpeg);
    assert_eq!(picture_at(&m, id, 0).await.unwrap(), None);
    let runs = ffmpeg.runs();
    assert_eq!(runs.len(), 2);
    assert!(runs[0].contains("trim=end=0.001,") && runs[1].contains("trim=end_frame=1,"));
}

#[tokio::test]
async fn nothing_written_is_no_picture() {
    let (pool, dir, id) = rig().await;
    let ffmpeg = Fake::new(b"");
    let m = maker(&pool, dir.path(), &ffmpeg);
    assert_eq!(strip(&m, id, 0).await.unwrap(), None);
    assert_eq!(picture_at(&m, id, 0).await.unwrap(), None);
    assert!(names(dir.path()).is_empty());
}

#[tokio::test]
async fn a_sound_a_still_and_a_video_not_made_have_no_pictures() {
    let (pool, dir, id) = rig().await;
    let ffmpeg = Fake::new(b"jpeg");
    let m = maker(&pool, dir.path(), &ffmpeg);
    for (kind, has) in [("audio", false), ("image", false), ("video", true)] {
        let item = crate::presentation::store::add_item(&pool, 7, id, kind, "t", "f", 1)
            .await
            .unwrap();
        assert_eq!(strip(&m, id, 0).await.unwrap().is_some(), has, "{kind}");
        sqlx::query("DELETE FROM presentation_items WHERE id = ?")
            .bind(item)
            .execute(&pool)
            .await
            .unwrap();
    }
    for (change, has) in [
        ("youtube_id = 'a-b_defghij'", true),
        ("normalized = 0", false),
        ("normalized = 1, youtube_id = '../x'", false),
    ] {
        let sql = format!("UPDATE videos SET {change}");
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(strip(&m, id, 1).await.unwrap().is_some(), has, "{change}");
    }
}

#[test]
fn a_strip_s_ffmpeg_takes_ten_key_pictures_side_by_side() {
    let args = text(&strip_args(
        Path::new("in.mp4"),
        7_200_000,
        5,
        Path::new("o.jpg"),
    ));
    let input = "-threads 1 -skip_frame nokey -noaccurate_seek -ss 3636.000 -i in.mp4 ";
    assert!(
        args.starts_with(&format!("-nostdin -hide_banner -y {input}")),
        "{args}"
    );
    assert_eq!(args.matches(" -i in.mp4").count(), 10);
    assert!(args.contains(
        "[9:v]trim=end_frame=1,setpts=0,scale=w='min(192,108*dar)':h='min(108,192/dar)',\
         pad=192:108:-1:-1,setsar=1[p9];"
    ));
    assert!(args.ends_with("[p8][p9]hstack=inputs=10 -frames:v 1 -q:v 5 o.jpg"));
}

#[test]
fn the_exact_picture_is_the_last_one_not_after_its_place() {
    let args = |first| {
        text(&exact_args(
            Path::new("in.mp4"),
            100_999,
            first,
            Path::new("o.jpg"),
        ))
    };
    let with = |trim| {
        format!(
            "-nostdin -hide_banner -y -noaccurate_seek -seek_timestamp 1 -ss 100.999 -copyts \
             -threads 3 -i in.mp4 -vf trim={trim},scale=640:-2,setpts=N/(25*TB) -r 25 -update 1 -q:v 4 o.jpg"
        )
    };
    assert_eq!(args(false), with("end=101.000"));
    assert_eq!(args(true), with("end_frame=1"));
    // A place far past any file (a request's number) is no overflow.
    let far = text(&exact_args(
        Path::new("in.mp4"),
        u64::MAX,
        false,
        Path::new("o.jpg"),
    ));
    assert!(far.contains("trim=end=18446744073709551.615,"), "{far}");
}
