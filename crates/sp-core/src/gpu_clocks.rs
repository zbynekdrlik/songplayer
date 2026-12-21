//! #317: SongPlayer holds the NVIDIA GPU's clocks fixed while it plays video
//! (`sp_server::playback::gpu_clocks`): the switch `gpu_clocks_hold` and the
//! `gpu_clocks` block of `GET /api/v1/status`.

use serde::{Deserialize, Serialize};

/// #317: whether SongPlayer holds the GPU's clocks while it plays video. ON
/// only for exactly `"true"` (trimmed); read live, so a change applies within
/// seconds (off = the clocks are freed at once).
pub const SETTING_GPU_CLOCKS_HOLD: &str = "gpu_clocks_hold";

/// #317: OFF by default: the clocks are held only on a PC where the stall
/// and the hold were measured (resolume-snv, where `true` is stored);
/// resolume-pp, a notebook card, is measured at its next power-on.
pub const DEFAULT_GPU_CLOCKS_HOLD: bool = false;

/// Whether a stored `gpu_clocks_hold` holds the clocks: ON only for an
/// explicit `"true"`, else [`DEFAULT_GPU_CLOCKS_HOLD`] when nothing is
/// stored. The ONE rule of the server and of Nastavenia.
pub fn gpu_clocks_hold(raw: Option<&str>) -> bool {
    raw.map_or(DEFAULT_GPU_CLOCKS_HOLD, |v| v.trim() == "true")
}

/// The `gpu_clocks_hold` a Nastavenia save sends: only when the checkbox
/// differs from the value the page loaded.
pub fn gpu_clocks_hold_to_send(loaded: Option<&str>, checked: bool) -> Option<String> {
    (gpu_clocks_hold(loaded) != checked).then(|| checked.to_string())
}

/// What became of the hold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuClocksState {
    /// The switch is off: the clocks are left to the driver.
    #[default]
    Off,
    /// The switch is on and nothing plays: the clocks are free.
    Idle,
    /// The graphics and the memory clock are fixed.
    Held,
    /// Only the graphics clock is fixed: the card refused the memory lock
    /// (`error` says why; laptops may not support it).
    HeldPartly,
    /// Fixed, but the card runs under the graphics clock for a reason of its
    /// own (a power cap, heat, a slowdown): left alone, `error` names it.
    Throttled,
    /// Fixed, but the card runs elsewhere (another program freed the
    /// clocks): set again, each time a while later.
    Moved,
    /// The card refused: it runs as without the switch (`error` says why).
    Refused,
    /// No NVIDIA card, or no NVIDIA driver (`error` says which).
    NoNvidia,
}

/// `GET /api/v1/status` → `gpu_clocks`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuClocksStatus {
    /// The setting `gpu_clocks_hold`, as last applied.
    pub enabled: bool,
    pub state: GpuClocksState,
    /// The graphics clock SongPlayer fixed, MHz; `null` while it fixes none.
    pub graphics_mhz: Option<u32>,
    /// The memory clock SongPlayer fixed, MHz; `null` while it fixes none.
    pub memory_mhz: Option<u32>,
    /// The clocks the card last said it runs at, while something is fixed
    /// (read every 10 s); `null` when it is not, or cannot say.
    pub running_graphics_mhz: Option<u32>,
    pub running_memory_mhz: Option<u32>,
    /// Since when `state` is so (UTC unix ms); `null` before the first check.
    pub since_ms: Option<i64>,
    /// Why the clocks are not (wholly) held, or could not be freed.
    pub error: Option<String>,
}

#[cfg(test)]
#[path = "gpu_clocks_tests.rs"]
mod tests;
