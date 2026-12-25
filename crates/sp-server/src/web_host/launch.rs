//! The host's files and names (#415, pure; the start: `client_win.rs`).
//!
//! - CEF: OBS's pinned build, `<tools>\cef\<sha>\`, downloaded by this PC from
//!   OBS and checked (`sp_web::bundle`). It is never in the installer.
//! - Our `sp-web-host.dll`: beside `MediaPlayer.exe`, brought by the
//!   installer, copied next to CEF's files at every start, because CEF's
//!   `bootstrap.exe` (there named `sp-web-host.exe`) loads it from its folder.
//! - `<data>\web-profile\`: the one profile of the browser, the logins of all
//!   pages. `<data>\web-host\`: its logs. `<data>\web-uploads\`: the files a
//!   person gave a page (`files.rs`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use sp_web::bundle::{HOST_DLL, NoBundle};
use sp_web::protocol::PIPE_SWITCH;
use sp_web::switches::Gpu;
use tokio::time::Instant;

/// The waits between the tries to get CEF; the last one repeats. Each try can
/// download 352 MB.
const CEF_AGAIN: [Duration; 4] = [
    Duration::from_secs(60),
    Duration::from_secs(600),
    Duration::from_secs(3_600),
    Duration::from_secs(21_600),
];
/// What the host and all its children may commit together.
pub const MEMORY_MB: usize = 4096;
/// The most of this PC's processor the browser and everything it starts may
/// take: a page gone wild stutters, the program does not.
pub const PROCESSOR_PERCENT: u8 = 50;
/// The folder of the browser's one profile; signing out deletes it.
pub const PROFILE: &str = "web-profile";
/// The host's own output (the text of a panic) in the folder of the logs.
pub const HOST_LOG: &str = "host.log";

/// The tries of one kind to get CEF: ahead, or for a page that is wanted now.
#[derive(Debug, Default)]
pub struct Tries {
    failed: usize,
    why: Option<String>,
    /// When it is tried again; `None` after a failure: not before
    /// SongPlayer's next start.
    again: Option<Instant>,
}

impl Tries {
    pub fn failed(&mut self, why: &NoBundle, now: Instant) {
        self.why = Some(why.to_string());
        self.again = match why {
            NoBundle::WrongSum(_) => None,
            NoBundle::Failed(_) => Some(now + CEF_AGAIN[self.failed.min(CEF_AGAIN.len() - 1)]),
        };
        self.failed += 1;
    }

    /// Why the last try failed.
    pub fn why(&self) -> Option<&str> {
        self.why.as_deref()
    }

    pub fn again(&self) -> Option<Instant> {
        self.again
    }

    /// Why it is not tried `now`.
    pub fn refused(&self, now: Instant) -> Option<&str> {
        let waits = self.again.is_none_or(|at| now < at);
        self.why().filter(|_| waits)
    }
}

#[derive(Debug, Clone)]
pub struct Files {
    pub dll: PathBuf,
    pub tools: PathBuf,
    pub profile: PathBuf,
    pub logs: PathBuf,
    pub uploads: PathBuf,
    /// How the browser draws. SongPlayer leaves it to Chromium; the selftest
    /// runs on a PC with no graphics card.
    pub gpu: Gpu,
}

/// What a started host is told.
#[derive(Debug, Clone)]
pub struct Setup {
    pub profile: PathBuf,
    pub logs: PathBuf,
    pub gpu: Gpu,
}

impl Files {
    /// `exe`: SongPlayer's own.
    pub fn new(exe: &Path, tools: PathBuf, data_dir: &Path) -> Self {
        Self {
            dll: exe.with_file_name(HOST_DLL),
            tools,
            profile: data_dir.join(PROFILE),
            logs: data_dir.join("web-host"),
            uploads: data_dir.join("web-uploads"),
            gpu: Gpu::Auto,
        }
    }
}

/// The pipe of SongPlayer `pid`'s `start`-th host: a new name every time, so
/// a dying host never takes the next one's.
pub fn pipe_name(pid: u32, start: u64) -> String {
    format!(r"\\.\pipe\songplayer-web-host-{pid}-{start}")
}

/// The host's one argument.
pub fn argument(pipe: &str) -> String {
    format!("--{PIPE_SWITCH}={pipe}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_are_beside_songplayer_and_in_its_data() {
        let dir = Path::new("pf").join("MediaPlayer");
        let data = Path::new("pd").join("SongPlayer");
        let f = Files::new(&dir.join("MediaPlayer.exe"), data.join("t"), &data);
        assert_eq!(f.dll, dir.join("sp-web-host.dll"));
        assert_eq!(f.tools, data.join("t"));
        assert_eq!(f.profile, data.join("web-profile"));
        assert_eq!(f.logs, data.join("web-host"));
        assert_eq!(f.uploads, data.join("web-uploads"));
    }

    #[test]
    fn cef_is_tried_again_after_growing_waits_and_never_after_a_wrong_sum() {
        let mut tries = Tries::default();
        let mut now = Instant::now();
        assert_eq!(tries.refused(now), None, "the first one at once");
        let disk = NoBundle::from("the disk is full".to_string());
        for s in [60, 600, 3_600, 21_600, 21_600] {
            tries.failed(&disk, now);
            let next = now + Duration::from_secs(s);
            assert_eq!(tries.again(), Some(next));
            let before = next - Duration::from_millis(1);
            assert_eq!(tries.refused(before), Some("the disk is full"));
            assert_eq!(tries.refused(next), None);
            now = next;
        }
        tries.failed(&NoBundle::WrongSum("another file".into()), now);
        let later = now + Duration::from_secs(1_000_000);
        assert_eq!(
            (tries.again(), tries.refused(later)),
            (None, Some("another file"))
        );
    }

    #[test]
    fn every_start_has_its_own_pipe() {
        let pipe = pipe_name(77, 2);
        assert_eq!(pipe, r"\\.\pipe\songplayer-web-host-77-2");
        assert_ne!(pipe, pipe_name(77, 3));
        assert_eq!(argument(&pipe), format!("--sp-pipe={pipe}"));
    }
}
