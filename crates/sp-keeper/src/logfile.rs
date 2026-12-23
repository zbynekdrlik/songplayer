//! `sp-keeper.log` in the app's data folder.

use std::io::Write;
use std::path::Path;

/// The size at which the log starts anew; the old one stays as `.old`.
pub const MAX_BYTES: u64 = 1_000_000;

/// Adds `line` to the log at `path`.
pub fn append(path: &Path, line: &str) -> std::io::Result<()> {
    if std::fs::metadata(path).is_ok_and(|m| m.len() >= MAX_BYTES) {
        std::fs::rename(path, path.with_extension("log.old"))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{line}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_starts_anew_and_keeps_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sp-keeper.log");
        let old = dir.path().join("sp-keeper.log.old");
        std::fs::write(&path, vec![b'x'; MAX_BYTES as usize - 1]).unwrap();
        append(&path, "a").unwrap();
        assert!(!old.exists());
        append(&path, "b").unwrap();
        append(&path, "c").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "b\nc\n");
        assert_eq!(std::fs::metadata(&old).unwrap().len(), MAX_BYTES + 1);
    }
}
