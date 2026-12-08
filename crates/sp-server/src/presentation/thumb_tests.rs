//! #362: an item's thumbnail.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::*;
use crate::test_item::{TranscodeRun, Transcoder};

/// Writes `bytes` to the output (the last argument) and records each run.
struct Fake {
    bytes: &'static [u8],
    fail: bool,
    hang: bool,
    runs: Mutex<Vec<Vec<OsString>>>,
}

impl Fake {
    fn new(bytes: &'static [u8], fail: bool) -> Self {
        Self {
            bytes,
            fail,
            hang: false,
            runs: Mutex::new(Vec::new()),
        }
    }
    fn runs(&self) -> usize {
        self.runs.lock().unwrap().len()
    }
}

impl Transcoder for Fake {
    fn run(&self, args: Vec<OsString>) -> TranscodeRun<'_> {
        let out = PathBuf::from(args.last().unwrap());
        self.runs.lock().unwrap().push(args);
        Box::pin(async move {
            if !self.bytes.is_empty() {
                std::fs::write(&out, self.bytes).unwrap();
            }
            if self.hang {
                std::future::pending::<()>().await;
            }
            if self.fail {
                Err("ffmpeg failed (exit 1): boom".into())
            } else {
                Ok(())
            }
        })
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(dir)
        .map(|r| {
            r.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    all.sort();
    all
}

#[test]
fn the_arguments_take_one_picture_scaled_to_the_width_and_end_with_the_output() {
    let a = args(Path::new("in.mp4"), Path::new("out.jpg"));
    let s: Vec<String> = a.iter().map(|x| x.to_string_lossy().into_owned()).collect();
    let i = s.iter().position(|x| x == "-i").unwrap();
    assert_eq!(s[i + 1], "in.mp4");
    let f = s.iter().position(|x| x == "-frames:v").unwrap();
    assert_eq!(s[f + 1], "1");
    let vf = s.iter().position(|x| x == "-vf").unwrap();
    assert_eq!(s[vf + 1], "thumbnail=25,scale=320:-2");
    assert_eq!(s.last().unwrap(), "out.jpg");
    assert!(s.contains(&"-nostdin".to_string()) && s.contains(&"-y".to_string()));
    assert_eq!((WIDTH, CANDIDATES), (320, 25));
}

#[test]
fn the_path_is_named_after_the_video_id() {
    assert_eq!(path(Path::new("/d"), 42), Path::new("/d/v42.jpg"));
}

#[tokio::test]
async fn a_thumbnail_is_made_once_then_kept() {
    let dir = tempfile::tempdir().unwrap();
    let thumbs = dir.path().join("thumbs");
    let fake = Fake::new(b"\xff\xd8jpeg", false);

    let first = ensure(&thumbs, 7, Path::new("v.mp4"), &fake).await.unwrap();
    assert_eq!(first, thumbs.join("v7.jpg"));
    assert_eq!(std::fs::read(&first).unwrap(), b"\xff\xd8jpeg");
    let again = ensure(&thumbs, 7, Path::new("v.mp4"), &fake).await.unwrap();
    assert_eq!(again, first);
    assert_eq!(fake.runs(), 1, "a kept thumbnail runs no ffmpeg");
    assert_eq!(names(&thumbs), ["v7.jpg"], "no temp left");
}

#[tokio::test]
async fn a_failed_run_leaves_no_file_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::new(b"half", true);
    let err = ensure(dir.path(), 3, Path::new("v.mp4"), &fake)
        .await
        .unwrap_err();
    assert!(err.contains("boom"), "{err}");
    assert!(names(dir.path()).is_empty(), "{:?}", names(dir.path()));
}

#[tokio::test]
async fn a_run_that_wrote_nothing_is_an_error_never_an_empty_thumbnail() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::new(b"", false);
    let err = ensure(dir.path(), 3, Path::new("v.mp4"), &fake)
        .await
        .unwrap_err();
    assert_eq!(err, "ffmpeg wrote no thumbnail");
    assert!(names(dir.path()).is_empty());
}

#[test]
fn forget_deletes_the_thumbnail_and_a_missing_one_is_fine() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(path(dir.path(), 5), b"x").unwrap();
    assert!(forget(dir.path(), 5));
    assert!(names(dir.path()).is_empty());
    assert!(forget(dir.path(), 5), "a missing thumbnail is no error");
}

#[test]
fn a_thumbnail_that_cannot_be_deleted_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    // A folder where the file should be: removing it as a file fails, and
    // not because it is missing.
    std::fs::create_dir(path(dir.path(), 6)).unwrap();
    assert!(!forget(dir.path(), 6));
}

#[test]
fn the_sweep_deletes_only_thumbnails_of_videos_that_are_gone() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "v1.jpg",
        "v2.jpg",
        "v3.jpg",
        "v4.making.jpg",
        "notes.txt",
        "vx.jpg",
    ] {
        std::fs::write(dir.path().join(name), b"x").unwrap();
    }
    let keep: std::collections::HashSet<i64> = [2].into_iter().collect();
    assert_eq!(sweep(dir.path(), &keep), 2);
    assert_eq!(
        names(dir.path()),
        ["notes.txt", "v2.jpg", "v4.making.jpg", "vx.jpg"]
    );
    assert_eq!(sweep(&dir.path().join("missing"), &keep), 0);
}

/// Deep review: an ffmpeg that hangs is given up after [`MAKE_TIMEOUT`],
/// leaves no file, and the next thumbnail is made.
#[tokio::test(start_paused = true)]
async fn a_run_that_hangs_is_given_up_and_frees_the_next() {
    assert_eq!(MAKE_TIMEOUT, std::time::Duration::from_secs(30));
    let dir = tempfile::tempdir().unwrap();
    let mut hung = Fake::new(b"half", false);
    hung.hang = true;
    let err = ensure(dir.path(), 8, Path::new("v.mp4"), &hung)
        .await
        .unwrap_err();
    assert_eq!(err, "ffmpeg took over 30 s");
    assert!(names(dir.path()).is_empty(), "{:?}", names(dir.path()));
    let fine = Fake::new(b"\xff\xd8jpeg", false);
    assert!(
        ensure(dir.path(), 9, Path::new("v.mp4"), &fine)
            .await
            .is_ok()
    );
}
