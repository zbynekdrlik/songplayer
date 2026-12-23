//! The JSON reports: `host.json` from the host itself, `report.json` from the
//! program that started it.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::TrialConfig;
use crate::frames::{PaintStats, Spread};
use crate::judge::Finding;
use crate::media::Player;
use crate::tone::SoundStats;

pub const HOST_REPORT: &str = "host.json";
pub const REPORT: &str = "report.json";

pub type Rgb = [u8; 3];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Click {
    pub x: i32,
    pub y: i32,
    /// From the click to the first picture whose watched pixel changed;
    /// `None` when none did within the wait.
    pub changed_after_ms: Option<f64>,
    pub before: Option<Rgb>,
    pub after: Option<Rgb>,
}

/// What the host measured.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostReport {
    /// The CEF build that ran, as it names itself.
    pub cef: String,
    pub cef_api_hash: String,
    /// The host was started through CEF's bootstrap with a sandbox.
    pub sandbox: bool,
    pub seconds: f64,
    /// Pictures that came as a buffer and as a texture.
    pub memory_pictures: u64,
    pub texture_pictures: u64,
    /// Pictures of an open drop-down list.
    pub popup_pictures: u64,
    pub pictures: PaintStats,
    /// Opening a texture, copying it on the GPU and waiting for the copy.
    pub texture_copy_ms: Option<Spread>,
    pub texture_adapter: Option<String>,
    pub sound: SoundStats,
    pub clicks: Vec<Click>,
    pub probes: BTreeMap<String, Rgb>,
    pub snapshots: Vec<String>,
    pub renderer_crashes: u64,
    /// Last state of the media in each frame of the page (`pages/probe.js`).
    pub media: BTreeMap<String, Value>,
    /// The media players of the main page and the decoders they used.
    pub players: Vec<Player>,
    pub refused: BTreeMap<String, u64>,
    pub problems: Vec<String>,
}

/// One process of the contained tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    /// `browser`, `renderer`, `gpu-process`, or a utility's own name.
    pub role: String,
    pub priority: String,
    /// `untrusted`, `low`, `medium`, `high`, `system`.
    pub integrity: String,
    /// The token has restricting SIDs (Chromium's sandbox sets them).
    pub restricted: bool,
    /// The token has admin rights.
    pub elevated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WindowInfo {
    pub pid: u32,
    pub class: String,
    pub title: String,
    pub size: (i32, i32),
}

/// A sound session one of the processes opened on a sound device.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SoundSession {
    pub pid: u32,
    pub device: String,
}

/// A socket of one of the processes, by its local address.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Socket {
    pub kind: String,
    pub local: String,
    pub role: String,
}

/// What was seen from outside while the host ran.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Watch {
    /// How many times the process tree was looked at.
    pub looks: u64,
    pub processes: Vec<ProcessInfo>,
    pub visible_windows: Vec<WindowInfo>,
    /// Hidden windows: they show that the search does see this tree.
    pub hidden_windows: usize,
    /// Sound devices the PC has; with none, `sound_sessions` proves nothing.
    pub sound_devices: usize,
    pub sound_sessions: Vec<SoundSession>,
    pub sockets: Vec<Socket>,
    pub processor_seconds: f64,
    pub peak_memory_mb: f64,
    pub errors: Vec<String>,
}

/// How the host's process ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// By itself, with this code.
    Exited(u32),
    /// Killed by the trial on purpose.
    Killed,
    /// It ran past its time and was ended.
    Overrun,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrialReport {
    pub config: TrialConfig,
    pub end: End,
    /// Missing when the host was killed or did not get to its end.
    pub host: Option<HostReport>,
    pub watch: Watch,
    /// Processes left 5 s after the host ended (then ended with the job).
    pub left_behind: usize,
    /// The end of what the host wrote to stdout and stderr.
    pub said: String,
    /// For a built-in page: what must be true of it, and whether it was.
    pub findings: Vec<Finding>,
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| format!("{} as JSON: {e}", path.display()))?;
    std::fs::write(path, text).map_err(|e| format!("writing {}: {e}", path.display()))
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// How far two colours are apart, in the channel that differs most.
pub fn colour_distance(a: Rgb, b: Rgb) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HOST_REPORT);
        let mut r = HostReport {
            cef: "150".into(),
            ..HostReport::default()
        };
        r.probes.insert("a".into(), [1, 2, 3]);
        write_json(&path, &r).unwrap();
        assert_eq!(read_json::<HostReport>(&path).unwrap(), r);
        assert!(read_json::<HostReport>(&dir.path().join("none")).is_err());
    }

    #[test]
    fn colours_differ_by_their_worst_channel() {
        assert_eq!(colour_distance([10, 20, 30], [12, 10, 30]), 10);
        assert_eq!(colour_distance([1, 1, 1], [1, 1, 1]), 0);
    }
}
