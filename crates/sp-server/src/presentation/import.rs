//! #362: a finished upload becomes a presentation item.
//!
//! 1. ffmpeg describes the file ([`Describe`]); [`probe::classify`] says
//!    image / video / audio, or refuses it.
//! 2. Its id is `up` + the first 9 hex digits of its sha256 (11 characters,
//!    the cache layout's id shape): the same file twice is ONE video row,
//!    imported once, and a second item points at it.
//! 3. ffmpeg makes the two sidecars into temp names in the cache
//!    ([`convert`]), renamed into the cache layout's names once both are
//!    made; the temps go on every path. A pair already there (the same file
//!    in another presentation, same title) is taken as it is. The caller
//!    runs ONE import at a time ([`ContainedFfmpeg`], outside the heavy slot
//!    with its own memory floor), so
//!    two imports of one file never race.
//! 4. Its row (`normalized = 1`, its files, its length, its title as an
//!    operator's) and its item (last) are written; the upload is deleted.

use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use sqlx::SqlitePool;

use super::convert::{audio_args, has_audio, video_args};
use super::probe::{self, MediaKind};
use super::store::add_item;
use super::upload::Finished;
use crate::downloader::cache;
use crate::test_item::{Transcoder, remove_temp};

/// The artist every uploaded item is filed under (its file names).
pub const ARTIST: &str = "Prezentacia";

/// What ffmpeg says about an input (its stderr of `-i <file>`).
pub type DescribeRun<'a> = Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>>;

/// Reads ffmpeg's description of a file (production: the box's ffmpeg).
pub trait Describe: Send + Sync {
    fn describe(&self, input: &Path) -> DescribeRun<'_>;
}

impl Describe for crate::test_item::Ffmpeg {
    /// `ffmpeg -hide_banner -i <file>`: it exits non-zero (no output named)
    /// after writing the description to stderr, which is the answer. No
    /// Linux test runs a real ffmpeg; [`probe::classify`] reads its text.
    #[cfg_attr(test, mutants::skip)]
    fn describe(&self, input: &Path) -> DescribeRun<'_> {
        let input = input.to_path_buf();
        Box::pin(async move {
            let mut cmd = tokio::process::Command::new(&self.0);
            cmd.arg("-nostdin")
                .arg("-hide_banner")
                .arg("-i")
                .arg(&input);
            cmd.stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped());
            crate::downloader::hide_console_window(&mut cmd);
            let out = cmd
                .output()
                .await
                .map_err(|e| format!("ffmpeg did not start: {e}"))?;
            Ok(String::from_utf8_lossy(&out.stderr).into_owned())
        })
    }
}

/// The box's ffmpeg as a heavy child (#203): each run at BELOW_NORMAL
/// priority with [`IMPORT_THREADS`] encoder threads, in a Job Object with
/// the heavy workers' CPU cap, affinity and low memory priority
/// (`lyrics::heavy_slot::assign_child_job`), killed when its task ends.
pub struct ContainedFfmpeg(pub PathBuf);

/// The encoder threads of an import's ffmpeg (x264 would size itself to
/// every logical core, crowded onto the heavy block's few).
pub const IMPORT_THREADS: &str = "3";

impl Transcoder for ContainedFfmpeg {
    /// Runs the real ffmpeg: no Linux test has one, the arguments are
    /// [`convert`]'s (tested).
    #[cfg_attr(test, mutants::skip)]
    fn run(&self, args: Vec<OsString>) -> crate::test_item::TranscodeRun<'_> {
        Box::pin(async move {
            let mut args = args;
            let out_at = args.len().saturating_sub(1);
            args.splice(out_at..out_at, ["-threads".into(), IMPORT_THREADS.into()]);
            let mut cmd = tokio::process::Command::new(&self.0);
            cmd.args(&args)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            // No console, and below the program's own threads (SongPlayer
            // runs HIGH; a child would start at NORMAL).
            #[cfg(windows)]
            cmd.creation_flags(0x0800_0000 | 0x0000_4000);
            let child = cmd
                .spawn()
                .map_err(|e| format!("ffmpeg did not start: {e}"))?;
            let _job = crate::lyrics::heavy_slot::assign_child_job(&child);
            let out = child
                .wait_with_output()
                .await
                .map_err(|e| format!("ffmpeg did not finish: {e}"))?;
            if out.status.success() {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&out.stderr);
            Err(format!("ffmpeg failed ({}): {}", out.status, stderr.trim()))
        })
    }
}

impl Describe for ContainedFfmpeg {
    #[cfg_attr(test, mutants::skip)] // as `Ffmpeg`'s: a short read, no containment needed
    fn describe(&self, input: &Path) -> DescribeRun<'_> {
        let input = input.to_path_buf();
        Box::pin(async move {
            let ffmpeg = crate::test_item::Ffmpeg(self.0.clone());
            ffmpeg.describe(&input).await
        })
    }
}

/// Why an upload did not become an item.
#[derive(Debug)]
pub enum ImportError {
    /// No stream ffmpeg can play.
    Unsupported,
    Read(std::io::Error),
    Describe(String),
    Transcode(String),
    Place(std::io::Error),
    Store(sqlx::Error),
}

impl std::fmt::Display for ImportError {
    #[cfg_attr(test, mutants::skip)] // texts for the log and the HTTP body
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => write!(f, "not a picture, a video or a sound ffmpeg can read"),
            Self::Read(e) => write!(f, "reading the upload failed: {e}"),
            Self::Describe(e) => write!(f, "ffmpeg could not describe the file: {e}"),
            Self::Transcode(e) => write!(f, "{e}"),
            Self::Place(e) => write!(f, "placing the files in the cache failed: {e}"),
            Self::Store(e) => write!(f, "the store failed: {e}"),
        }
    }
}

/// The item's id in the cache layout: `up` + 9 hex digits of its sha256.
pub fn upload_id(sha256_hex: &str) -> String {
    format!("up{}", &sha256_hex[..9])
}

/// The id of a photo's pair in the cache layout: `uq` + 9 hex digits of its
/// sha256 (#378: one picture and a second of silence). A photo sent before
/// #378 lies under `up` as a 2 h still: a new upload of it never takes that
/// pair (the cache sweep removes it once no row has it).
pub fn photo_id(sha256_hex: &str) -> String {
    format!("uq{}", &sha256_hex[..9])
}

/// The title an upload is shown under: its file name without the
/// extension (the whole name when that leaves nothing).
pub fn title_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.trim().is_empty() => stem.trim().to_string(),
        _ => name.trim().to_string(),
    }
}

/// What became of an upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    pub item_id: i64,
    pub video_id: i64,
    pub kind: MediaKind,
}

/// Import `upload` into presentation `presentation_id` (see the module doc).
pub async fn import(
    pool: &SqlitePool,
    cache_dir: &Path,
    presentation_id: i64,
    upload: &Finished,
    describe: &dyn Describe,
    transcoder: &dyn Transcoder,
    now_ms: i64,
) -> Result<Imported, ImportError> {
    let result = import_file(
        pool,
        cache_dir,
        presentation_id,
        upload,
        describe,
        transcoder,
        now_ms,
    )
    .await;
    if let Err(e) = remove_temp(&upload.path) {
        tracing::warn!(%e, path = %upload.path.display(), "presentation: the upload could not be removed");
    }
    result
}

async fn import_file(
    pool: &SqlitePool,
    cache_dir: &Path,
    presentation_id: i64,
    upload: &Finished,
    describe: &dyn Describe,
    transcoder: &dyn Transcoder,
    now_ms: i64,
) -> Result<Imported, ImportError> {
    let text = describe
        .describe(&upload.path)
        .await
        .map_err(ImportError::Describe)?;
    let probe = probe::classify(&text).ok_or(ImportError::Unsupported)?;
    let sha = crate::peer::hash::sha256_file(&upload.path, 0)
        .await
        .map_err(ImportError::Read)?;
    let id = match probe.kind {
        MediaKind::Image => photo_id(&sha),
        _ => upload_id(&sha),
    };
    let title = title_of(&upload.name);
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM videos WHERE playlist_id = ? AND youtube_id = ? AND normalized = 1",
    )
    .bind(presentation_id)
    .bind(&id)
    .fetch_optional(pool)
    .await
    .map_err(ImportError::Store)?;
    let video_id = match existing {
        Some(video_id) => video_id,
        None => {
            let finals = (
                cache_dir.join(cache::video_filename(&title, ARTIST, &id, false)),
                cache_dir.join(cache::audio_filename(&title, ARTIST, &id, false)),
            );
            let temps = (
                cache_dir.join(format!("pres-{id}.importing-video")),
                cache_dir.join(format!("pres-{id}.importing-audio")),
            );
            // The same file in another presentation under the same title:
            // its pair is made already (and may be playing) — never made
            // again over it.
            let reusable =
                finals.0.is_file() && finals.1.is_file() && has_picture(describe, &finals.0).await;
            if !reusable {
                let sound = has_audio(&probe, &text);
                let tools = (describe, transcoder);
                let made = make(&upload.path, &probe, sound, &temps, &finals, tools).await;
                for temp in [&temps.0, &temps.1] {
                    if let Err(e) = remove_temp(temp) {
                        tracing::warn!(%e, path = %temp.display(), "presentation: a temp file could not be removed");
                    }
                }
                made?;
            }
            let length = match probe.kind {
                MediaKind::Image => Some(super::convert::PICTURE_MS),
                _ => probe.duration_ms,
            };
            record(pool, presentation_id, &id, &title, length, &finals)
                .await
                .map_err(ImportError::Store)?
        }
    };
    let item_id = add_item(
        pool,
        presentation_id,
        video_id,
        probe.kind.as_str(),
        &title,
        &upload.name,
        now_ms,
    )
    .await
    .map_err(ImportError::Store)?;
    tracing::info!(
        presentation_id,
        item_id,
        video_id,
        kind = probe.kind.as_str(),
        bytes = upload.size,
        "presentation: an upload is an item"
    );
    Ok(Imported {
        item_id,
        video_id,
        kind: probe.kind,
    })
}

/// Whether `video` reads as a video (ffmpeg names a video stream in it):
/// a pair already in the cache is taken only then.
async fn has_picture(describe: &dyn Describe, video: &Path) -> bool {
    match describe.describe(video).await {
        Ok(text) => probe::classify(&text).is_some_and(|p| p.video_codec.is_some()),
        Err(_) => false,
    }
}

async fn make(
    input: &Path,
    probe: &probe::Probe,
    sound: bool,
    temps: &(PathBuf, PathBuf),
    finals: &(PathBuf, PathBuf),
    tools: (&dyn Describe, &dyn Transcoder),
) -> Result<(), ImportError> {
    let (describe, transcoder) = tools;
    let video: Vec<OsString> = video_args(input, probe, &temps.0);
    transcoder
        .run(video)
        .await
        .map_err(ImportError::Transcode)?;
    // ffmpeg can exit 0 with no picture written (a filter that emitted
    // nothing): the made video must itself read as a video.
    let made = describe
        .describe(&temps.0)
        .await
        .map_err(ImportError::Describe)?;
    if probe::classify(&made).is_none_or(|p| p.video_codec.is_none()) {
        return Err(ImportError::Transcode(
            "ffmpeg wrote no picture into the video".to_string(),
        ));
    }
    let audio = audio_args(input, probe, sound, &temps.1);
    transcoder
        .run(audio)
        .await
        .map_err(ImportError::Transcode)?;
    std::fs::rename(&temps.0, &finals.0).map_err(ImportError::Place)?;
    std::fs::rename(&temps.1, &finals.1).map_err(ImportError::Place)?;
    Ok(())
}

async fn record(
    pool: &SqlitePool,
    presentation_id: i64,
    id: &str,
    title: &str,
    duration_ms: Option<u64>,
    finals: &(PathBuf, PathBuf),
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO videos (playlist_id, youtube_id, title, song, artist, metadata_source, \
             gemini_failed, duration_ms, file_path, audio_file_path, normalized) \
         VALUES (?, ?, ?, ?, ?, 'manual', 0, ?, ?, ?, 1) RETURNING id",
    )
    .bind(presentation_id)
    .bind(id)
    .bind(title)
    .bind(title)
    .bind(ARTIST)
    .bind(duration_ms.map(|ms| ms as i64))
    .bind(finals.0.to_string_lossy().into_owned())
    .bind(finals.1.to_string_lossy().into_owned())
    .fetch_one(pool)
    .await
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;
