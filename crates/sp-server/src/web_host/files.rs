//! The files a person gives a page (#415): copies in `<data>\web-uploads\`,
//! under names of SongPlayer's own. A path of the PC never comes from a
//! browser, and the page sees no name of the person's.
//!
//! Each question for files has one [`Folder`]. It is deleted with its last
//! holder: the question, then the page that got the files, or an upload that
//! is still written. What a killed SongPlayer left goes at the next start.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tracing::{info, warn};

/// The longest file: Cloudflare takes 100 MB in one request.
pub const MAX_BYTES: u64 = 90_000_000;
/// What stays free on the disk, which SongPlayer's own data is on too.
const KEEP_FREE: u64 = 10_000_000_000;
/// A closing page can have a file open for a moment.
const TRIES: u32 = 60;
const TRY_EVERY: Duration = Duration::from_secs(1);

/// Whether one more file may come with `free` bytes on the disk (`None`: not
/// known, which is no reason to refuse it).
pub(super) fn has_room(free: Option<u64>) -> bool {
    free.is_none_or(|free| free >= KEEP_FREE + MAX_BYTES)
}

pub struct Folder(PathBuf);

impl Folder {
    /// It is made with its first file.
    pub fn new(path: PathBuf) -> Arc<Self> {
        Arc::new(Self(path))
    }
}

impl Drop for Folder {
    /// Often under the pages' lock, so a thread of its own does it.
    fn drop(&mut self) {
        let path = std::mem::take(&mut self.0);
        let run = move || match remove(&path, TRIES, TRY_EVERY) {
            Ok(true) => info!("web host: the files given to a page are deleted"),
            Ok(false) => {}
            Err(e) => warn!(%e, "web host: files given to a page stay until the next start"),
        };
        let started = std::thread::Builder::new()
            .name("web-files".into())
            .spawn(run);
        if let Err(e) = started {
            warn!(%e, "web host: files given to a page stay until the next start");
        }
    }
}

/// Delete a folder with what is in it; `false`: there is none.
pub(super) fn remove(path: &Path, tries: u32, every: Duration) -> std::io::Result<bool> {
    let mut left = tries;
    loop {
        left = left.saturating_sub(1);
        match std::fs::remove_dir_all(path) {
            Ok(()) => return Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) if left == 0 => return Err(e),
            Err(_) => std::thread::sleep(every),
        }
    }
}

/// Delete what the last SongPlayer left.
pub fn empty(dir: &Path) {
    match remove(dir, 1, Duration::ZERO) {
        Ok(true) => info!("web host: old files given to pages are deleted"),
        Ok(false) => {}
        Err(e) => warn!(%e, "web host: old files given to pages could not be deleted"),
    }
}

/// The place for one file. Kept while it is written.
pub struct Slot {
    pub(super) folder: Arc<Folder>,
    /// The file's number in its question, from 1.
    pub number: u32,
    pub path: PathBuf,
}

impl Slot {
    /// `name`: the person's; only its extension is used, because pages go by
    /// it.
    pub(super) fn new(folder: Arc<Folder>, number: u32, name: &str) -> Self {
        let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
        let good = (1..=10).contains(&extension.len())
            && extension.bytes().all(|b| b.is_ascii_alphanumeric());
        let file = if good {
            format!("subor-{number}.{}", extension.to_ascii_lowercase())
        } else {
            format!("subor-{number}")
        };
        let path = folder.0.join(file);
        Self {
            folder,
            number,
            path,
        }
    }

    /// The empty file, in its folder.
    pub async fn create(&self) -> std::io::Result<tokio::fs::File> {
        tokio::fs::create_dir_all(&self.folder.0).await?;
        tokio::fs::File::create_new(&self.path).await
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_file_gets_a_name_of_ours_and_keeps_its_extension() {
        let folder = Folder::new(PathBuf::from("x").join("7"));
        for (given, name) in [
            ("Môj život.JPG", "subor-3.jpg"),
            ("a.tar.gz", "subor-3.gz"),
            ("..\\..\\evil.exe:stream", "subor-3"),
            ("a.b/../../c", "subor-3"),
            ("a.jpg ", "subor-3"),
            ("a.0123456789", "subor-3.0123456789"),
            ("a.01234567890", "subor-3"),
            ("a.žlt", "subor-3"),
            ("a.", "subor-3"),
            ("jpg", "subor-3"),
            ("", "subor-3"),
        ] {
            let slot = Slot::new(folder.clone(), 3, given);
            assert_eq!(
                slot.path,
                PathBuf::from("x").join("7").join(name),
                "{given}"
            );
            assert_eq!(slot.number, 3);
        }
    }

    #[test]
    fn a_nearly_full_disk_takes_no_file() {
        assert!(has_room(None));
        assert!(has_room(Some(10_090_000_000)));
        assert!(!has_room(Some(10_089_999_999)));
    }

    /// Wait until `path` is gone.
    pub(crate) fn gone(path: &Path) -> bool {
        (0..1000).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            !path.exists()
        })
    }

    #[tokio::test]
    async fn a_folder_goes_with_its_last_holder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("7");
        let folder = Folder::new(path.clone());
        let slot = Slot::new(folder.clone(), 1, "a.txt");
        drop(slot.create().await.unwrap());
        assert!(slot.path.is_file());
        assert!(slot.create().await.is_err(), "it is there already");
        drop(folder);
        assert!(path.exists());
        drop(slot);
        assert!(gone(&path));
        assert!(dir.path().exists());
    }

    #[test]
    fn a_folder_that_cannot_go_is_tried_as_often_as_said() {
        let dir = tempfile::tempdir().unwrap();
        // A file is no folder: no try can succeed.
        let file = dir.path().join("a");
        std::fs::write(&file, "x").unwrap();
        let since = std::time::Instant::now();
        assert!(remove(&file, 3, Duration::from_millis(20)).is_err());
        assert!(since.elapsed() >= Duration::from_millis(40));
        let since = std::time::Instant::now();
        assert!(remove(&file, 1, Duration::from_secs(30)).is_err());
        assert!(since.elapsed() < Duration::from_secs(20));
        assert!(!remove(&dir.path().join("b"), 1, Duration::ZERO).unwrap());
    }

    #[test]
    fn what_was_left_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("web-uploads");
        std::fs::create_dir_all(old.join("3")).unwrap();
        std::fs::write(old.join("3").join("subor-1.txt"), "x").unwrap();
        empty(&old);
        assert!(!old.exists() && dir.path().exists());
        empty(&old);
    }
}
