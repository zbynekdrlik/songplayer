//! #384: a finished upload waits for its import ON DISK.
//!
//! A restart (every deploy restarts SongPlayer) used to lose the files that
//! were uploaded whole and waited for their import: the waiting imports
//! lived only in memory and the next start deleted their files. Now `done`
//! keeps the file as `<uid>.ready` next to `<uid>.ready.json` (its
//! presentation, name, size and when it was sent); the import deletes the
//! file and then forgets the record; a start imports what is [`left`], in
//! the order it was sent.

use std::path::{Path, PathBuf};

use super::upload::Finished;

/// A finished upload still waiting for its import.
#[derive(Debug, PartialEq, Eq)]
pub struct Pending {
    pub uid: String,
    pub presentation_id: i64,
    pub finished: Finished,
    /// When `done` came (ms): the order across restarts.
    pub order_ms: i64,
}

/// What the record holds (the uid is its file name).
#[derive(serde::Serialize, serde::Deserialize)]
struct Record {
    presentation_id: i64,
    name: String,
    size: u64,
    order_ms: i64,
}

fn ready(dir: &Path, uid: &str) -> PathBuf {
    dir.join(format!("{uid}.ready"))
}

fn record(dir: &Path, uid: &str) -> PathBuf {
    dir.join(format!("{uid}{RECORD}"))
}

const RECORD: &str = ".ready.json";

/// Keep `finished` (still at `<uid>.part`) for its import: the file is
/// renamed `<uid>.ready` (a start deletes only `.part` files) and its
/// record written next to it, through a temp and a rename. The kept file.
pub fn keep(
    dir: &Path,
    presentation_id: i64,
    uid: &str,
    finished: Finished,
    order_ms: i64,
) -> std::io::Result<Finished> {
    let path = ready(dir, uid);
    std::fs::rename(&finished.path, &path)?;
    let body = serde_json::to_vec(&Record {
        presentation_id,
        name: finished.name.clone(),
        size: finished.size,
        order_ms,
    })
    .map_err(std::io::Error::other)?;
    let temp = dir.join(format!("{uid}.ready.json.tmp"));
    std::fs::write(&temp, body)?;
    std::fs::rename(&temp, record(dir, uid))?;
    Ok(Finished {
        path,
        name: finished.name,
        size: finished.size,
    })
}

/// The import of `uid` ended (it deleted the file): forget its record, and
/// the file if it is still there. How many of the two could not be removed
/// (one already gone is no failure).
pub fn forget(dir: &Path, uid: &str) -> usize {
    let mut failed = 0;
    for path in [record(dir, uid), ready(dir, uid)] {
        if let Err(e) = std::fs::remove_file(&path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%e, path = %path.display(), "presentation: a kept upload could not be removed");
            failed += 1;
        }
    }
    failed
}

/// Every upload still waiting, in the order it was sent (`order_ms`, then
/// the upload's number). A record whose file is gone, or that cannot be
/// read, is removed.
pub fn left(dir: &Path) -> Vec<Pending> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut all: Vec<Pending> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let uid = name.strip_suffix(RECORD)?.to_string();
            let kept = std::fs::read(entry.path())
                .ok()
                .and_then(|b| serde_json::from_slice::<Record>(&b).ok())
                .filter(|_| ready(dir, &uid).is_file());
            let Some(r) = kept else {
                tracing::warn!(
                    uid,
                    "presentation: a kept upload without its file is dropped"
                );
                forget(dir, &uid);
                return None;
            };
            Some(Pending {
                finished: Finished {
                    path: ready(dir, &uid),
                    name: r.name,
                    size: r.size,
                },
                uid,
                presentation_id: r.presentation_id,
                order_ms: r.order_ms,
            })
        })
        .collect();
    all.sort_by(|a, b| {
        (a.order_ms, number(&a.uid), &a.uid).cmp(&(b.order_ms, number(&b.uid), &b.uid))
    });
    all
}

/// The upload's number `n` of `u<pid>-<n>` (counted up per start).
pub fn number(uid: &str) -> u64 {
    uid.rsplit_once('-')
        .and_then(|(_, n)| n.parse().ok())
        .unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "pending_tests.rs"]
mod tests;
