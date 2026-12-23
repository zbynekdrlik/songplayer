//! #380: the pictures of the shared Player's seek bar, for any video row (a
//! song, a dub, a presentation's item).
//!
//! - A strip ([`strip`]): ten small pictures of one tenth of the file
//!   (`sp_core::scrub`), made the first time a finger is on that tenth and
//!   kept as `<cache>/{youtube id}_scrub_{n}.jpg`. ffmpeg opens the file ten
//!   times and takes the key picture before each place, so a strip costs
//!   about the same for a 2 h file as for a song. A file with few key
//!   pictures (slides, one a minute) shows an earlier one there.
//! - An exact picture ([`picture_at`]), where a paused video was sought to;
//!   not kept.
//!
//! One ffmpeg at a time together with the thumbnails (`thumb::MAKING`), each
//! only with the import's free memory. It holds `cache::SONG_FILES` from
//! reading the row to its end: on Windows a file open for reading cannot be
//! renamed or replaced. No play path takes that lock.
//!
//! The kept strips go with their video's other files (`cache_sweep_plan`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use sp_core::scrub::{PICTURES, Place, STRIPS, picture_ms};
use sp_decoder::{MediaStream, SymphoniaAudioReader};
use sqlx::SqlitePool;

use super::thumb;
use crate::downloader::cache::SONG_FILES;
use crate::presentation::import::IMPORT_THREADS;
use crate::test_item::Transcoder;

/// A strip's one picture.
const W: u32 = 192;
const H: u32 = 108;
/// An exact picture's width.
const EXACT_W: u32 = 640;

/// What makes the pictures.
pub struct Maker<'a> {
    pub pool: &'a SqlitePool,
    pub cache_dir: &'a Path,
    pub transcoder: &'a dyn Transcoder,
    /// Whether the PC has the free memory for an ffmpeg now.
    pub has_memory: &'a (dyn Fn() -> bool + Sync),
}

/// A video's files, when it has a picture to show.
struct Files {
    youtube_id: String,
    video: PathBuf,
    audio: PathBuf,
}

/// `None`: no such row, not made yet, or an item that is a sound or a still.
async fn files_of(pool: &SqlitePool, video_id: i64) -> Result<Option<Files>, String> {
    type Row = (String, String, String);
    let row: Option<Row> = sqlx::query_as(concat!(
        "SELECT youtube_id, file_path, audio_file_path FROM videos \
         WHERE id = ? AND normalized = 1 \
         AND file_path IS NOT NULL AND audio_file_path IS NOT NULL \
         AND NOT EXISTS (SELECT 1 FROM presentation_items i \
                         WHERE i.video_id = videos.id AND i.item_kind IN ('audio', 'image')) \
         AND ",
        super::store::not_web_page!("videos.id"), // #415
    ))
    .bind(video_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| format!("reading the video: {e}"))?;
    // The id becomes a file name.
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    Ok(row
        .filter(|(id, ..)| id.chars().all(plain))
        .map(|(youtube_id, video, audio)| Files {
            youtube_id,
            video: video.into(),
            audio: audio.into(),
        }))
}

/// Where strip `n` of `youtube_id` is kept.
pub fn strip_path(cache_dir: &Path, youtube_id: &str, n: usize) -> PathBuf {
    cache_dir.join(format!("{youtube_id}_scrub_{n}.jpg"))
}

/// Strip `n` of a file `length_ms` long.
fn strip_args(video: &Path, length_ms: u64, n: usize, out: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-nostdin", "-hide_banner", "-y"].map(Into::into).into();
    let mut graph = String::new();
    let mut side_by_side = String::new();
    for picture in 0..PICTURES {
        let at = seconds(picture_ms(Place { strip: n, picture }, length_ms));
        // One decoder thread each, and the key picture only: no GOP decoded.
        for arg in "-threads 1 -skip_frame nokey -noaccurate_seek -ss".split(' ') {
            args.push(arg.into());
        }
        args.extend([at.into(), "-i".into(), video.into()]);
        graph += &format!(
            "[{picture}:v]trim=end_frame=1,setpts=0,\
             scale=w='min({W},{H}*dar)':h='min({H},{W}/dar)',pad={W}:{H}:-1:-1,setsar=1[p{picture}];"
        );
        side_by_side += &format!("[p{picture}]");
    }
    graph += &format!("{side_by_side}hstack=inputs={PICTURES}");
    args.extend(["-filter_complex".into(), graph.into()]);
    args.extend(["-frames:v", "1", "-q:v", "5"].map(Into::into));
    args.push(out.into());
    args
}

/// The picture that stands at `ms`: the last one not after it (a recording of
/// slides may have one a minute), the last of all past the end. Each picture
/// from the key one before it is written over the one before. `first`: the
/// file's first picture, for a place before it. The times are the file's own
/// (`-seek_timestamp`, `-copyts`): its first picture may not be at 0.
fn exact_args(video: &Path, ms: u64, first: bool, out: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-nostdin", "-hide_banner", "-y", "-noaccurate_seek"]
        .map(Into::into)
        .into();
    args.extend(["-seek_timestamp".into(), "1".into(), "-ss".into()]);
    args.extend([seconds(ms).into(), "-copyts".into()]);
    // Its decoder's threads too: a 4K AV1 decoder would take every core.
    args.extend(["-threads".into(), IMPORT_THREADS.into()]);
    args.extend(["-i".into(), video.into(), "-vf".into()]);
    let end = match first {
        true => "end_frame=1".to_string(),
        false => format!("end={}", seconds(ms.saturating_add(1))),
    };
    args.push(format!("trim={end},scale={EXACT_W}:-2,setpts=N/(25*TB)").into());
    args.extend(["-r", "25", "-update", "1", "-q:v", "4"].map(Into::into));
    args.push(out.into());
    args
}

/// ffmpeg's seconds.
fn seconds(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

/// The length the Player's bar shows: the audio's.
async fn length_of(audio: PathBuf) -> Result<u64, String> {
    tokio::task::spawn_blocking(move || SymphoniaAudioReader::open(&audio))
        .await
        .map_err(|e| format!("reading the length: {e}"))?
        .map(|a| a.duration_ms())
        .map_err(|e| format!("reading the length: {e}"))
}

/// A strip, and whether ffmpeg made it just now (the live gate's proof).
#[derive(Debug, PartialEq, Eq)]
pub struct Strip {
    pub jpeg: Vec<u8>,
    pub made: bool,
}

/// Strip `n` of video `video_id` as a JPEG; `None` = there is none, or no
/// memory to make it now.
pub async fn strip(m: &Maker<'_>, video_id: i64, n: usize) -> Result<Option<Strip>, String> {
    let kept = |jpeg| Ok(Some(Strip { jpeg, made: false }));
    if n >= STRIPS {
        return Ok(None);
    }
    let Some(files) = files_of(m.pool, video_id).await? else {
        return Ok(None);
    };
    let done = strip_path(m.cache_dir, &files.youtube_id, n);
    if let Ok(kept_jpeg) = tokio::fs::read(&done).await {
        return kept(kept_jpeg);
    }
    let _one = thumb::MAKING.lock().await;
    // Another ask may have made it while this one waited.
    if let Ok(kept_jpeg) = tokio::fs::read(&done).await {
        return kept(kept_jpeg);
    }
    let _files = SONG_FILES.lock().await;
    let Some(files) = files_of(m.pool, video_id).await? else {
        return Ok(None);
    };
    if !(m.has_memory)() {
        return Ok(None);
    }
    let length_ms = length_of(files.audio).await?;
    let temp = done.with_extension("making.jpg");
    if !thumb::run(
        &temp,
        strip_args(&files.video, length_ms, n, &temp),
        m.transcoder,
    )
    .await?
    {
        return Ok(None);
    }
    thumb::place(&temp, &done).await?;
    let made = tokio::fs::read(&done).await;
    made.map(|jpeg| Some(Strip { jpeg, made: true }))
        .map_err(|e| format!("reading the strip: {e}"))
}

/// The picture of video `video_id` at `ms`; `None` as [`strip`].
pub async fn picture_at(m: &Maker<'_>, video_id: i64, ms: u64) -> Result<Option<Vec<u8>>, String> {
    let _one = thumb::MAKING.lock().await;
    let _files = SONG_FILES.lock().await;
    let Some(files) = files_of(m.pool, video_id).await? else {
        return Ok(None);
    };
    if !(m.has_memory)() {
        return Ok(None);
    }
    // One name: a run cut off by a page that left is written over by the next.
    let temp = m.cache_dir.join("player_picture.making.jpg");
    let args = |first| exact_args(&files.video, ms, first, &temp);
    if !thumb::run(&temp, args(false), m.transcoder).await?
        && !thumb::run(&temp, args(true), m.transcoder).await?
    {
        return Ok(None);
    }
    let made = tokio::fs::read(&temp).await;
    let _ = tokio::fs::remove_file(&temp).await;
    made.map(Some)
        .map_err(|e| format!("reading the picture: {e}"))
}

#[cfg(test)]
#[path = "scrub_tests.rs"]
mod tests;
