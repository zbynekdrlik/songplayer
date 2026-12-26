//! #364: UxPlay as SongPlayer's child — how it is started, and the
//! supervisor that keeps it to the settings.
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
//! - **Supervisor** ([`Supervisor::step`], pure over a [`Launcher`]): runs
//!   the receiver while `airplay_enabled` is on, stops it when the switch
//!   goes off or the name / PIN change (then starts it again with them,
//!   once the killed one reported its exit — at most [`STOP_WAIT`], then it
//!   is killed again and left), and starts it again after an exit with the
//!   ASIO host's backoff (2 / 10 / 30 / 60 … s, a run of 60 s resets it).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tracing::{info, warn};

use super::receiver::{AUDIO_PORT, VIDEO_PORT};
use crate::audio_host::restart::after_host_end;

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

/// What the receiver should run with now (from the settings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub enabled: bool,
    pub name: String,
    pub pin: String,
}

/// A running UxPlay.
pub trait Running: Send {
    /// `Some(why)` once it has exited.
    fn exited(&mut self) -> Option<String>;
    /// Stop it (a kill; nothing waits).
    fn stop(&mut self);
    fn pid(&self) -> u32;
}

/// Starts UxPlay with `args`; an error names why it could not.
pub trait Launcher: Send {
    fn launch(&mut self, args: &[String]) -> Result<Box<dyn Running>, String>;
}

/// The supervisor's state on the status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChildStatus {
    /// `off` | `running` | `waiting`
    pub state: &'static str,
    pub reason: Option<String>,
    pub pid: Option<u32>,
    pub starts: u64,
    pub exits: u64,
}

/// How long a UxPlay killed for changed settings may take to exit before
/// it is killed again and the next one starts anyway (100 ns: 5 s). Until
/// it exits it may still hold its ports (TCP 7000, mDNS).
pub const STOP_WAIT: i64 = 50_000_000;

/// See the module doc. Instants are 100 ns.
pub struct Supervisor {
    running: Option<(Box<dyn Running>, Wanted, i64)>,
    /// A UxPlay killed for changed settings, and when, until it exited.
    stopping: Option<(Box<dyn Running>, i64)>,
    /// What the last start (or the run that ended) was made with: a change
    /// while waiting ends the wait.
    tried: Option<Wanted>,
    failures: u32,
    next_start: i64,
    pub status: ChildStatus,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self {
            running: None,
            stopping: None,
            tried: None,
            failures: 0,
            next_start: 0,
            status: ChildStatus {
                state: "off",
                ..ChildStatus::default()
            },
        }
    }
}

impl Supervisor {
    /// One pass (every ~1 s): `now` 100 ns.
    pub fn step(&mut self, wanted: &Wanted, now: i64, launcher: &mut dyn Launcher) {
        if !self.stopped_one_gone(now) {
            self.status.state = if wanted.enabled { "waiting" } else { "off" };
            return;
        }
        if let Some((child, ran_with, since)) = self.running.as_mut() {
            if let Some(why) = child.exited() {
                warn!(why = %why, "airplay: UxPlay exited");
                let ran = now - *since;
                self.running = None;
                self.status.exits += 1;
                let (failures, wait) = after_host_end(self.failures, ran);
                self.failures = failures;
                self.next_start = now + wait;
                self.status.state = "waiting";
                self.status.reason = Some(format!("UxPlay exited: {why}"));
                self.status.pid = None;
            } else if !wanted.enabled || ran_with != wanted {
                info!(
                    enabled = wanted.enabled,
                    "airplay: stopping UxPlay (the settings changed)"
                );
                child.stop();
                self.stopping = self.running.take().map(|(child, _, _)| (child, now));
                self.status.pid = None;
                self.status.state = if wanted.enabled { "waiting" } else { "off" };
                self.status.reason = None;
                self.failures = 0;
                // nothing failed: no backoff, only the killed one's exit
                self.tried = None;
                self.next_start = now;
                return;
            } else {
                return;
            }
        }
        if !wanted.enabled {
            self.status.state = "off";
            self.status.reason = None;
            return;
        }
        if self.tried.as_ref().is_some_and(|t| t != wanted) {
            // other settings than the failed ones: no reason to wait
            self.failures = 0;
            self.next_start = now;
        }
        if now < self.next_start {
            // on again inside a wait: say so, never "off"
            self.status.state = "waiting";
            return;
        }
        self.tried = Some(wanted.clone());
        let args = uxplay_args(&wanted.name, &wanted.pin);
        match launcher.launch(&args) {
            Ok(child) => {
                info!(pid = child.pid(), name = %wanted.name, "airplay: UxPlay started");
                self.status.starts += 1;
                self.status.state = "running";
                self.status.reason = None;
                self.status.pid = Some(child.pid());
                self.running = Some((child, wanted.clone(), now));
            }
            Err(why) => {
                warn!(why = %why, "airplay: UxPlay could not be started");
                let (failures, wait) = after_host_end(self.failures, 0);
                self.failures = failures;
                self.next_start = now + wait;
                self.status.state = "waiting";
                self.status.reason = Some(why);
            }
        }
    }

    /// The UxPlay killed for changed settings is gone: it reported its exit,
    /// or [`STOP_WAIT`] passed (then it is killed again and left).
    fn stopped_one_gone(&mut self, now: i64) -> bool {
        let Some((child, since)) = self.stopping.as_mut() else {
            return true;
        };
        if let Some(why) = child.exited() {
            info!(why = %why, "airplay: the stopped UxPlay exited");
        } else if now - *since < STOP_WAIT {
            return false;
        } else {
            warn!("airplay: the stopped UxPlay did not exit in 5 s — killed again, started anew");
            child.stop();
        }
        self.stopping = None;
        true
    }

    /// Stop UxPlay for good (the shutdown).
    pub fn stop(&mut self) {
        if let Some((mut child, _, _)) = self.running.take() {
            child.stop();
        }
        if let Some((mut child, _)) = self.stopping.take() {
            child.stop();
        }
        self.status.state = "off";
        self.status.pid = None;
    }
}

#[cfg(test)]
#[path = "child_tests.rs"]
mod tests;
