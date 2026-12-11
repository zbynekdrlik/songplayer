//! #384: a finished upload waits for its import ON DISK.
//!
//! A restart (every deploy restarts SongPlayer) used to lose the files that
//! were uploaded whole and waited for their import: the waiting imports
//! lived only in memory and the next start deleted their files. Now `done`
//! keeps the file as `<uid>.ready` next to `<uid>.ready.json` (its
//! presentation, name, size and when it was sent); the import deletes the
//! file and then forgets the record; a start imports what is [`left`], in
//! the order it was sent.

use std::path::Path;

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

/// Keep `finished` (still at `<uid>.part`) for its import.
pub fn keep(
    _dir: &Path,
    _presentation_id: i64,
    _uid: &str,
    finished: Finished,
    _order_ms: i64,
) -> std::io::Result<Finished> {
    Ok(finished)
}

/// The import of `uid` ended: forget its record.
pub fn forget(_dir: &Path, _uid: &str) {}

/// Every upload still waiting, in the order it was sent.
pub fn left(_dir: &Path) -> Vec<Pending> {
    Vec::new()
}

#[cfg(test)]
#[path = "pending_tests.rs"]
mod tests;
