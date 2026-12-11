//! #362 page redesign (owner 8.12.2026, mockup `docs/mockups/presentations-v1.html`):
//! an item's thumbnail — ONE JPEG of its made video, [`WIDTH`] pixels wide,
//! made at the first ask and kept as `<data dir>/thumbs/v<video id>.jpg`.
//!
//! - The picture is ffmpeg's `thumbnail` pick among the first
//!   [`CANDIDATES`] pictures (a video's first picture is often black); a
//!   still's every picture is the same one.
//! - One thumbnail is made at a time, process-wide ([`MAKING`]): a page of
//!   twenty new tiles asks twenty times and never starts twenty ffmpegs.
//! - Written under a temp name, renamed when made: a half-written JPEG is
//!   never served. A run that wrote nothing is an error, never an empty file.
//! - The file goes with its video row ([`forget`]); a video's made files never
//!   change under its id (an upload's id is its sha256, a YouTube item's its
//!   YouTube id), so a kept thumbnail is never stale.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::test_item::Transcoder;

/// The thumbnail's width in pixels (the height keeps the aspect, even).
pub const WIDTH: u32 = 320;

/// How many of the video's first pictures ffmpeg's `thumbnail` filter picks
/// the most typical one from.
pub const CANDIDATES: u32 = 25;

/// How long one ffmpeg run may take: a run that hangs on a bad file is
/// killed (its child `kill_on_drop`) and never holds [`MAKING`] for the
/// next tile.
pub const MAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// One thumbnail, or one picture of the seek bar (`scrub`), made at a time.
pub(super) static MAKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Where video `video_id`'s thumbnail lives.
pub fn path(dir: &Path, video_id: i64) -> PathBuf {
    dir.join(format!("v{video_id}.jpg"))
}

/// The temp name it is written under (`.jpg` last: ffmpeg picks the image
/// writer from the extension).
fn temp_path(dir: &Path, video_id: i64) -> PathBuf {
    dir.join(format!("v{video_id}.making.jpg"))
}

/// ffmpeg's arguments: the output is the LAST one (the transcoder puts its
/// thread count before it).
pub fn args(video: &Path, out: &Path) -> Vec<OsString> {
    vec![
        "-nostdin".into(),
        "-hide_banner".into(),
        "-y".into(),
        "-i".into(),
        video.into(),
        "-frames:v".into(),
        "1".into(),
        "-vf".into(),
        format!("thumbnail={CANDIDATES},scale={WIDTH}:-2").into(),
        "-q:v".into(),
        "4".into(),
        out.into(),
    ]
}

/// Video `video_id`'s thumbnail, made from `video` when there is none yet.
pub async fn ensure(
    dir: &Path,
    video_id: i64,
    video: &Path,
    transcoder: &dyn Transcoder,
) -> Result<PathBuf, String> {
    let done = path(dir, video_id);
    if is_file(&done).await {
        return Ok(done);
    }
    let _one = MAKING.lock().await;
    // Another ask may have made it while this one waited.
    if is_file(&done).await {
        return Ok(done);
    }
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| format!("the thumbnail folder: {e}"))?;
    let temp = temp_path(dir, video_id);
    if !run(&temp, args(video, &temp), transcoder).await? {
        return Err("ffmpeg wrote no thumbnail".into());
    }
    place(&temp, &done).await?;
    Ok(done)
}

/// Run ffmpeg, which writes `temp`, for [`MAKE_TIMEOUT`] at most. `false` = it
/// had no picture to write. Only `true` leaves a file.
pub(super) async fn run(
    temp: &Path,
    args: Vec<OsString>,
    transcoder: &dyn Transcoder,
) -> Result<bool, String> {
    let made = tokio::time::timeout(MAKE_TIMEOUT, transcoder.run(args))
        .await
        .unwrap_or_else(|_| Err(format!("ffmpeg took over {} s", MAKE_TIMEOUT.as_secs())));
    let written = tokio::fs::metadata(temp).await.map_or(0, |m| m.len());
    if made.is_err() || written == 0 {
        let _ = tokio::fs::remove_file(temp).await;
    }
    made.map(|()| written > 0)
}

/// Give the made picture its name.
pub(super) async fn place(temp: &Path, done: &Path) -> Result<(), String> {
    if let Err(e) = tokio::fs::rename(temp, done).await {
        let _ = tokio::fs::remove_file(temp).await;
        return Err(format!("placing the picture: {e}"));
    }
    Ok(())
}

async fn is_file(p: &Path) -> bool {
    tokio::fs::metadata(p).await.is_ok_and(|m| m.is_file())
}

/// Delete video `video_id`'s thumbnail (its row is gone). A missing file is
/// no error; `false` = a thumbnail is still there (WARN).
pub fn forget(dir: &Path, video_id: i64) -> bool {
    match std::fs::remove_file(path(dir, video_id)) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => {
            tracing::warn!(video_id, %e, "presentation: a thumbnail not deleted");
            false
        }
    }
}

/// Delete every thumbnail whose video is not in `keep` (a presentation
/// deleted as a whole takes its video rows with it). Only `v<digits>.jpg`
/// names are touched; returns how many went.
pub fn sweep(dir: &Path, keep: &std::collections::HashSet<i64>) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut gone = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|n| n.strip_prefix('v'))
            .and_then(|n| n.strip_suffix(".jpg"))
            .and_then(|n| n.parse::<i64>().ok())
        else {
            continue;
        };
        if !keep.contains(&id) && std::fs::remove_file(entry.path()).is_ok() {
            gone += 1;
        }
    }
    gone
}

#[cfg(test)]
#[path = "thumb_tests.rs"]
mod tests;
