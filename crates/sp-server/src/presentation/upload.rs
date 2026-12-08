//! #362: an upload in parts. Cloudflare (the dashboard's public path) caps
//! a request body at 100 MB, so the browser sends a file in [`CHUNK`]
//! parts: `start` (its name and size) → each part at its index, any order,
//! a part sent again simply rewritten → `finish` with the file's sha256.
//!
//! - The parts are written in place into `<dir>/<uid>.part` (one file,
//!   each part at `index × CHUNK`), so no part is held in memory.
//! - `finish` takes the file only when every part came (each one checked
//!   to its exact length against the announced size) and, when the client
//!   sends one, the sha256 is its; else it says why and keeps the parts (a
//!   resend completes it). The browser sends no sha256 (it would have to
//!   read a whole video into memory to make one); a script may.
//! - An upload not touched for [`IDLE`] is dropped with its file
//!   ([`Uploads::sweep`]).

use std::collections::HashMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One part's size (the last one may be shorter).
pub const CHUNK: u64 = 8_388_608; // 8 MiB

/// The body limit of the part route: one part and 1 KiB to spare.
pub const PART_BODY_LIMIT: usize = 8_389_632;

/// The largest file taken.
pub const MAX_SIZE: u64 = 4_294_967_296; // 4 GiB

/// How long an upload may wait between two parts.
pub const IDLE: Duration = Duration::from_secs(3_600);

/// Why an upload step was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum UploadError {
    /// A size of 0 or over [`MAX_SIZE`].
    Size,
    /// A name that is empty, over 200 characters, or carries a path or a
    /// control character.
    Name,
    /// No such upload (never started, finished or swept).
    Unknown,
    /// An index past the last part, or a part of the wrong length.
    Part,
    /// `finish` before every part came: how many are missing.
    Missing(u64),
    /// `finish` with another sha256 than the parts make.
    Checksum,
    /// The disk.
    Io(String),
}

impl std::fmt::Display for UploadError {
    #[cfg_attr(test, mutants::skip)] // texts for the log and the HTTP body
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Size => write!(f, "the size must be 1 byte to 4 GiB"),
            Self::Name => write!(
                f,
                "the file name is not a plain name of 1 to 200 characters"
            ),
            Self::Unknown => write!(f, "no such upload"),
            Self::Part => write!(f, "the part does not fit the announced size"),
            Self::Missing(n) => write!(f, "{n} part(s) missing"),
            Self::Checksum => write!(f, "the sha256 does not match the parts"),
            Self::Io(e) => write!(f, "the disk: {e}"),
        }
    }
}

/// How many parts a file of `size` bytes has.
pub fn parts(size: u64) -> u64 {
    size.div_ceil(CHUNK)
}

/// The exact length part `index` of a `size`-byte file must have.
pub fn part_len(size: u64, index: u64) -> Option<u64> {
    let start = index.checked_mul(CHUNK)?;
    (start < size).then(|| (size - start).min(CHUNK))
}

/// A plain file name a browser may send: 1..=200 characters, no path
/// separator, no control character.
pub fn valid_name(name: &str) -> bool {
    let n = name.chars().count();
    (1..=200).contains(&n)
        && !name
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control())
}

struct Upload {
    /// The presentation it was started for: a part or a finish for another
    /// one is refused as an unknown upload.
    owner: i64,
    name: String,
    size: u64,
    got: Vec<bool>,
    touched: Instant,
}

/// The uploads in progress, under `dir`.
pub struct Uploads {
    dir: PathBuf,
    open: Mutex<HashMap<String, Upload>>,
    next: std::sync::atomic::AtomicU64,
}

/// A finished upload: its file and the name it came under.
#[derive(Debug, PartialEq, Eq)]
pub struct Finished {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

impl Uploads {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            open: Mutex::new(HashMap::new()),
            next: std::sync::atomic::AtomicU64::new(1),
        }
    }

    fn path(&self, uid: &str) -> PathBuf {
        self.dir.join(format!("{uid}.part"))
    }

    /// Announce a file; its upload id.
    pub fn start(
        &self,
        owner: i64,
        name: &str,
        size: u64,
        now: Instant,
    ) -> Result<String, UploadError> {
        if size == 0 || size > MAX_SIZE {
            return Err(UploadError::Size);
        }
        if !valid_name(name) {
            return Err(UploadError::Name);
        }
        std::fs::create_dir_all(&self.dir).map_err(|e| UploadError::Io(e.to_string()))?;
        let n = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let uid = format!("u{}-{n}", std::process::id());
        std::fs::File::create(self.path(&uid)).map_err(|e| UploadError::Io(e.to_string()))?;
        let upload = Upload {
            owner,
            name: name.to_string(),
            size,
            got: vec![false; parts(size) as usize],
            touched: now,
        };
        self.lock().insert(uid.clone(), upload);
        Ok(uid)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Upload>> {
        self.open.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Write part `index` (its exact length, [`part_len`]).
    pub fn put(
        &self,
        owner: i64,
        uid: &str,
        index: u64,
        bytes: &[u8],
        now: Instant,
    ) -> Result<(), UploadError> {
        let size = {
            let open = self.lock();
            let upload = open.get(uid).filter(|u| u.owner == owner);
            upload.ok_or(UploadError::Unknown)?.size
        };
        if part_len(size, index) != Some(bytes.len() as u64) {
            return Err(UploadError::Part);
        }
        let io = |e: std::io::Error| UploadError::Io(e.to_string());
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(self.path(uid))
            .map_err(io)?;
        file.seek(SeekFrom::Start(index * CHUNK)).map_err(io)?;
        file.write_all(bytes).map_err(io)?;
        file.flush().map_err(io)?;
        let mut open = self.lock();
        let upload = open.get_mut(uid).ok_or(UploadError::Unknown)?;
        upload.got[index as usize] = true;
        upload.touched = now;
        Ok(())
    }

    /// Take the whole file once every part came and `sha256` (hex), when
    /// given, is what the parts make.
    pub async fn finish(
        &self,
        owner: i64,
        uid: &str,
        sha256: Option<&str>,
    ) -> Result<Finished, UploadError> {
        let (name, size) = {
            let open = self.lock();
            let upload = open
                .get(uid)
                .filter(|u| u.owner == owner)
                .ok_or(UploadError::Unknown)?;
            let missing = upload.got.iter().filter(|g| !**g).count() as u64;
            if missing > 0 {
                return Err(UploadError::Missing(missing));
            }
            (upload.name.clone(), upload.size)
        };
        let path = self.path(uid);
        if let Some(sha256) = sha256 {
            let found = crate::peer::hash::sha256_file(&path, 0)
                .await
                .map_err(|e| UploadError::Io(e.to_string()))?;
            if !found.eq_ignore_ascii_case(sha256) {
                return Err(UploadError::Checksum);
            }
        }
        self.lock().remove(uid);
        Ok(Finished { path, name, size })
    }

    /// Drop every upload idle for [`IDLE`] by `now`, with its file; how
    /// many went.
    pub fn sweep(&self, now: Instant) -> usize {
        let gone: Vec<String> = {
            let mut open = self.lock();
            let gone: Vec<String> = open
                .iter()
                .filter(|(_, u)| now.saturating_duration_since(u.touched) >= IDLE)
                .map(|(uid, _)| uid.clone())
                .collect();
            for uid in &gone {
                open.remove(uid);
            }
            gone
        };
        for uid in &gone {
            if let Err(e) = crate::test_item::remove_temp(&self.path(uid)) {
                tracing::warn!(uid, %e, "presentation upload: an idle part file could not be removed");
            }
        }
        gone.len()
    }

    /// Delete every part file left in the directory (a restart forgets its
    /// uploads, so each one there is an orphan); how many went.
    pub fn clear_orphans(&self) -> usize {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return 0;
        };
        let mut gone = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "part") && std::fs::remove_file(&path).is_ok()
            {
                gone += 1;
            }
        }
        gone
    }

    /// The directory the parts are written in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

#[cfg(test)]
#[path = "upload_tests.rs"]
mod tests;
