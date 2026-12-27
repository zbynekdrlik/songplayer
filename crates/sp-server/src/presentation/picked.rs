//! #430: the files the operator picked in the app's own dialog.
//!
//! In the app's window `<input type="file">` opens nothing (WebView2 159 in
//! an app that runs as administrator), so the app opens the dialog
//! (`src-tauri/src/picker.rs`). The page gets a key, the name and the size,
//! never a path, and reads a file by its key in the parts it uploads: it can
//! read what the operator picked and nothing else.

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;

use super::upload::CHUNK;

/// A picked file, as the page is told of it.
#[derive(Debug, Serialize)]
pub struct PickedFile {
    pub key: usize,
    pub name: String,
    pub size: u64,
}

/// Every file picked since the app started: an earlier choice may still be
/// uploading when the next one is made.
#[derive(Default)]
pub struct PickedFiles {
    paths: Mutex<Vec<PathBuf>>,
}

impl PickedFiles {
    /// Take a choice, in its order. A file whose size cannot be read is told
    /// with 0, which the upload refuses under its name.
    pub fn add(&self, picked: Vec<PathBuf>) -> Vec<PickedFile> {
        let mut paths = self.lock();
        picked
            .into_iter()
            .map(|path| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let told = PickedFile {
                    key: paths.len(),
                    name: name.into_owned(),
                    size: std::fs::metadata(&path).map_or(0, |m| m.len()),
                };
                paths.push(path);
                told
            })
            .collect()
    }

    /// `len` bytes of file `key` from `start`; fewer at its end, never more
    /// than one upload part.
    pub fn part(&self, key: usize, start: u64, len: u64) -> std::io::Result<Vec<u8>> {
        let path = self.lock().get(key).cloned();
        let path = path.ok_or(std::io::ErrorKind::NotFound)?;
        let mut file = std::fs::File::open(path)?;
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(len.min(CHUNK)).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<PathBuf>> {
        self.paths.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
#[path = "picked_tests.rs"]
mod tests;
