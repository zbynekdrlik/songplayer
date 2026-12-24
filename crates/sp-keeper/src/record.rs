//! `crash-restarts.json` in the app's data folder: the newest unplanned ends.
//! The keeper alone writes it; the app reads it.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use sp_core::crash_restarts::CrashEnd;

/// How many ends the file keeps.
pub const KEPT: usize = 20;

pub fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join("crash-restarts.json")
}

/// The ends, oldest first; none when there is no file.
pub fn read(path: &Path) -> Result<Vec<CrashEnd>, String> {
    let said = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| said(&e)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(said(&e)),
    }
}

/// Adds `end`; an unreadable file is replaced and told in the error, with
/// `end` written.
pub fn append(path: &Path, end: CrashEnd) -> Result<(), String> {
    let (mut ends, lost) = match read(path) {
        Ok(ends) => (ends, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    ends.push(end);
    let from = ends.len().saturating_sub(KEPT);
    let bytes = serde_json::to_vec_pretty(&ends[from..]).map_err(|e| e.to_string())?;
    // A rename puts the whole file in place at once.
    let new = path.with_extension("json.new");
    std::fs::write(&new, bytes)
        .and_then(|()| std::fs::rename(&new, path))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    lost.map_or(Ok(()), |e| {
        Err(format!("started anew, it was unreadable: {e}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(at_ms: i64) -> CrashEnd {
        CrashEnd {
            at_ms,
            exit_code: Some(3),
            ran_s: 9,
            streak: 1,
            restart_in_s: Some(2),
        }
    }

    #[test]
    fn the_newest_ends_are_kept_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = path_in(dir.path());
        assert_eq!(path.file_name().unwrap(), "crash-restarts.json");
        assert_eq!(read(&path), Ok(vec![]));
        for at in 1..=22 {
            append(&path, end(at)).unwrap();
        }
        let kept: Vec<i64> = read(&path).unwrap().iter().map(|e| e.at_ms).collect();
        assert_eq!(kept, (3..=22).collect::<Vec<_>>());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_broken_file_is_told_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = path_in(dir.path());
        std::fs::write(&path, "{").unwrap();
        assert!(read(&path).unwrap_err().contains("crash-restarts.json"));
        assert!(append(&path, end(7)).unwrap_err().contains("started anew"));
        assert_eq!(read(&path), Ok(vec![end(7)]));
    }

    #[test]
    fn a_folder_that_is_not_there_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = path_in(&dir.path().join("gone"));
        assert!(append(&path, end(1)).is_err());
        // A path that cannot be read as a file is no "there is none".
        assert!(read(dir.path()).is_err());
    }
}
