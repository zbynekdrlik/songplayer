//! #364: UxPlay as SongPlayer's child — how it is started.
//!
//! - **Command line** ([`uxplay_args`]): the name, Apple's PIN pairing,
//!   the fixed legacy ports (`-p`: TCP 7000/7001/7100, UDP 6000/6001/7011,
//!   so a firewall group can name them), the name as set (`-nh`: no
//!   `@hostname` added; a second phone waits while one casts, UxPlay's
//!   default), the decrypted H.264 to
//!   [`VIDEO_PORT`](super::receiver::VIDEO_PORT) and the decoded sound to
//!   [`AUDIO_PORT`](super::receiver::AUDIO_PORT) on 127.0.0.1. Nothing
//!   paces them: both leave UxPlay as they arrive (`udpsink sync=false`).
//!   Their TIME is in their RTP stamps (#364 round 8): the bundle's patched
//!   UxPlay stamps each buffer with its phone-clock time
//!   (`scripts/uxplay/patches/0001-…`), and both payloaders send that time
//!   as it is (`timestamp-offset=0 perfect-rtptime=false`: RTP time = phone
//!   time × rate mod 2^32), the one clock [`Feed`](crate::screen_share::phone::feed::Feed) puts
//!   picture and sound on.
//! - **Environment** ([`uxplay_env`]): the bundle's own `bin` first on
//!   `PATH`, GStreamer's plugin dir, scanner and registry inside the bundle
//!   and the data dir — no plugin from anywhere else is loaded.
//! - **What keeps it to the settings**: [`supervisor`](crate::screen_share::supervisor)
//!   with [`UXPLAY`].

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::receiver::{AUDIO_PORT, VIDEO_PORT};
use crate::screen_share::supervisor::Program;

/// UxPlay for the supervisor.
pub const UXPLAY: Program = Program {
    tag: "airplay",
    name: "UxPlay",
    args: |w| uxplay_args(&w.name, &w.pin),
};

/// UxPlay's command line (module doc).
pub fn uxplay_args(name: &str, pin: &str) -> Vec<String> {
    [
        "-n",
        name,
        "-nh",
        "-pin",
        pin,
        "-p",
        "-vrtp",
        &format!(
            "config-interval=1 timestamp-offset=0 perfect-rtptime=false ! udpsink host=127.0.0.1 port={VIDEO_PORT} sync=false"
        ),
        "-artp",
        &format!(
            "pt=96 timestamp-offset=0 perfect-rtptime=false ! udpsink host=127.0.0.1 port={AUDIO_PORT} sync=false"
        ),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Follows UxPlay's output (the pinned commit's own lines): whether a phone's
/// mirroring runs. It ends with its own line, with the phone's connection (a
/// mirroring that broke off prints no line; a phone out of reach is let go by
/// UxPlay after 15 s), or with UxPlay.
pub struct MirrorWatch {
    runs: Arc<AtomicBool>,
    /// The sockets of the open connections.
    open: Vec<String>,
    /// Those of them that were open when the mirroring started: UxPlay does
    /// not say which one it is.
    mirrors: Vec<String>,
}

impl MirrorWatch {
    pub fn new(runs: Arc<AtomicBool>) -> Self {
        Self {
            runs,
            open: Vec::new(),
            mirrors: Vec::new(),
        }
    }

    /// One line of UxPlay's output.
    pub fn line(&mut self, line: &str) {
        if line.starts_with("Accepted IPv") {
            let socket = line.split_once("socket ").map(|(_, rest)| rest);
            self.open
                .extend(socket.and_then(|s| Some(s.split_once(',')?.0.to_string())));
        } else if line == "raop_rtp_mirror starting mirroring" {
            self.mirrors = self.open.clone();
            self.runs.store(true, Ordering::Relaxed);
        } else if line == "raop_rtp_mirror->running is no longer true" {
            self.runs.store(false, Ordering::Relaxed);
        } else if let Some(closed) = line.strip_prefix("Connection closed on socket ") {
            self.open.retain(|s| s != closed);
            self.mirrors.retain(|s| s != closed);
            if self.mirrors.is_empty() {
                self.runs.store(false, Ordering::Relaxed);
            }
        }
    }
}

impl Drop for MirrorWatch {
    fn drop(&mut self) {
        self.runs.store(false, Ordering::Relaxed);
    }
}

/// The unpacked bundle (`uxplay/` of the release zip).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bundle {
    pub root: PathBuf,
}

impl Bundle {
    pub fn exe(&self) -> PathBuf {
        self.root.join("bin").join("uxplay.exe")
    }
}

/// UxPlay's environment (module doc), `registry` the GStreamer registry
/// file it keeps between starts.
pub fn uxplay_env(
    bundle: &Bundle,
    system_path: Option<OsString>,
    registry: &Path,
) -> Vec<(&'static str, OsString)> {
    let bin = bundle.root.join("bin");
    let mut parts = vec![bin];
    if let Some(p) = system_path {
        parts.extend(std::env::split_paths(&p));
    }
    let path = std::env::join_paths(parts).unwrap_or_default();
    vec![
        ("PATH", path),
        (
            "GST_PLUGIN_SYSTEM_PATH",
            bundle
                .root
                .join("lib")
                .join("gstreamer-1.0")
                .into_os_string(),
        ),
        ("GST_PLUGIN_PATH", OsString::new()),
        (
            "GST_PLUGIN_SCANNER",
            bundle
                .root
                .join("libexec")
                .join("gstreamer-1.0")
                .join("gst-plugin-scanner.exe")
                .into_os_string(),
        ),
        ("GST_REGISTRY", registry.as_os_str().to_owned()),
    ]
}

#[cfg(test)]
#[path = "child_tests.rs"]
mod tests;
