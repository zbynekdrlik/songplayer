//! The host's files and names (#415, pure; the start: `client_win.rs`).
//!
//! - CEF: OBS's pinned build, `<tools>\cef\<sha>\`, downloaded by this PC from
//!   OBS and checked (`sp_web::bundle`). It is never in the installer.
//! - Our `sp-web-host.dll`: beside `MediaPlayer.exe`, brought by the
//!   installer, copied next to CEF's files at every start, because CEF's
//!   `bootstrap.exe` (there named `sp-web-host.exe`) loads it from its folder.
//! - `<data>\web-profile\`: the one profile of the browser, the logins of all
//!   pages. `<data>\web-host\`: its logs.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sp_web::bundle::HOST_DLL;
use sp_web::protocol::PIPE_SWITCH;
use sp_web::switches::Gpu;

/// Between two tries to get CEF: each one can download 352 MB.
pub const BUNDLE_AGAIN: Duration = Duration::from_secs(600);
/// What the host and all its children may commit together.
pub const MEMORY_MB: usize = 4096;
/// The most of this PC's processor the browser and everything it starts may
/// take: a page gone wild stutters, the program does not.
pub const PROCESSOR_PERCENT: u8 = 50;
/// The host's own output (the text of a panic) in the folder of the logs.
pub const HOST_LOG: &str = "host.log";

#[derive(Debug, Clone)]
pub struct Files {
    pub dll: PathBuf,
    pub tools: PathBuf,
    pub profile: PathBuf,
    pub logs: PathBuf,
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
            profile: data_dir.join("web-profile"),
            logs: data_dir.join("web-host"),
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
    }

    #[test]
    fn every_start_has_its_own_pipe() {
        let pipe = pipe_name(77, 2);
        assert_eq!(pipe, r"\\.\pipe\songplayer-web-host-77-2");
        assert_ne!(pipe, pipe_name(77, 3));
        assert_eq!(argument(&pipe), format!("--sp-pipe={pipe}"));
    }
}
