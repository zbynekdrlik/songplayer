//! #317: what the hold takes from NVML's C interface (pure and Linux-tested;
//! the calls through `nvml.dll` are `win.rs`'s): the return codes, the
//! structures and constants, and which of several cards it is.
//!
//! Source: NVIDIA's public `nvml.h` (API version 13, as published in
//! github.com/NVIDIA/go-nvml `gen/nvml/nvml.h`) and the NVML API reference,
//! <https://docs.nvidia.com/deploy/nvml-api/>. The entry points used, every
//! one answering an `nvmlReturn_t` (an `int`) with the C calling convention:
//!
//! | entry point | signature after the name |
//! |---|---|
//! | `nvmlInit_v2`, `nvmlShutdown` | `(void)` |
//! | `nvmlErrorString` | `(nvmlReturn_t) -> const char *` |
//! | `nvmlDeviceGetCount_v2` | `(unsigned int *)` |
//! | `nvmlDeviceGetHandleByIndex_v2` | `(unsigned int, nvmlDevice_t *)` |
//! | `nvmlDeviceGetName` | `(nvmlDevice_t, char *, unsigned int)` |
//! | `nvmlDeviceGetMemoryInfo` | `(nvmlDevice_t, nvmlMemory_t *)` |
//! | `nvmlDeviceGetMaxClockInfo`, `nvmlDeviceGetClockInfo` | `(nvmlDevice_t, nvmlClockType_t, unsigned int *)` |
//! | `nvmlDeviceGetSupportedMemoryClocks` | `(nvmlDevice_t, unsigned int *count, unsigned int *MHz)` |
//! | `nvmlDeviceGetSupportedGraphicsClocks` | `(nvmlDevice_t, unsigned int memoryMHz, unsigned int *count, unsigned int *MHz)` |
//! | `nvmlDeviceSetGpuLockedClocks`, `nvmlDeviceSetMemoryLockedClocks` | `(nvmlDevice_t, unsigned int minMHz, unsigned int maxMHz)` |
//! | `nvmlDeviceResetGpuLockedClocks`, `nvmlDeviceResetMemoryLockedClocks` | `(nvmlDevice_t)` |
//! | `nvmlDeviceGetCurrentClocksEventReasons` (older drivers: `…ThrottleReasons`, deprecated in API 13), optional | `(nvmlDevice_t, unsigned long long *)` |
//!
//! What the header says of the locks: both need administrator rights, both
//! go back to the default "after system reboot or driver reload", the
//! graphics lock is there from Volta on and the memory lock from Ampere on.
//! There is no call that reads a locked range back.

use sp_gpu::{AdapterInfo, pick_adapter};

use super::card::CardError;

/// `NVML_SUCCESS`.
pub const SUCCESS: i32 = 0;
/// `NVML_ERROR_NOT_SUPPORTED`: the card does not have this.
pub const NOT_SUPPORTED: i32 = 3;
/// `NVML_ERROR_DRIVER_NOT_LOADED`: no NVIDIA driver runs.
pub const DRIVER_NOT_LOADED: i32 = 9;
/// `NVML_ERROR_LIBRARY_NOT_FOUND`: the driver's own library is missing.
pub const LIBRARY_NOT_FOUND: i32 = 12;
/// `NVML_ERROR_FUNCTION_NOT_FOUND`: this driver's NVML does not have this.
pub const FUNCTION_NOT_FOUND: i32 = 13;
/// `NVML_ERROR_GPU_NOT_FOUND`: no GPU.
pub const GPU_NOT_FOUND: i32 = 28;

/// `NVML_CLOCK_GRAPHICS` of `nvmlClockType_t`.
pub const CLOCK_GRAPHICS: i32 = 0;
/// `NVML_CLOCK_MEM` of `nvmlClockType_t`.
pub const CLOCK_MEM: i32 = 2;

/// `NVML_DEVICE_NAME_V2_BUFFER_SIZE`: the longest name, its NUL included.
pub const NAME_LEN: usize = 96;
/// The most supported clocks read (a card lists a handful of memory clocks
/// and, in steps of 15 MHz, some hundred graphics clocks); a longer list is
/// NVML's error.
pub const MAX_CLOCKS: usize = 1024;

/// The entry points that say what limits the clocks, newest first: a driver
/// without the first has the second; one without either is not asked (a
/// low clock then counts as freed, never as throttled).
pub const REASONS_ENTRY_POINTS: [&str; 2] = [
    "nvmlDeviceGetCurrentClocksEventReasons",
    "nvmlDeviceGetCurrentClocksThrottleReasons",
];

/// `nvmlClocksEventReasonSwPowerCap`.
pub const SW_POWER_CAP: u64 = 0x04;
/// `nvmlClocksThrottleReasonHwSlowdown`.
pub const HW_SLOWDOWN: u64 = 0x08;
/// `nvmlClocksEventReasonSwThermalSlowdown`.
pub const SW_THERMAL_SLOWDOWN: u64 = 0x20;
/// `nvmlClocksThrottleReasonHwThermalSlowdown`.
pub const HW_THERMAL_SLOWDOWN: u64 = 0x40;
/// `nvmlClocksThrottleReasonHwPowerBrakeSlowdown`.
pub const HW_POWER_BRAKE: u64 = 0x80;

/// The reasons that hold the graphics clock under a lock: a power cap, a
/// slowdown, heat, a power brake (the five bits above, OR-ed; one literal, as
/// an OR of disjoint bits would leave `|` → `^` mutants that change
/// nothing). Idle, sync boost, the display clock and the board's policies
/// are not throttles of a lock.
pub const THROTTLE_REASONS: u64 = 0xEC;

/// Whether `reasons` hold the graphics clock down.
pub fn throttles(reasons: u64) -> bool {
    reasons & THROTTLE_REASONS != 0
}

/// The throttle reasons in `reasons`, by name, for the status and the log.
pub fn reason_names(reasons: u64) -> Vec<&'static str> {
    [
        (SW_POWER_CAP, "power cap"),
        (HW_SLOWDOWN, "hardware slowdown"),
        (SW_THERMAL_SLOWDOWN, "thermal slowdown"),
        (HW_THERMAL_SLOWDOWN, "hardware thermal slowdown"),
        (HW_POWER_BRAKE, "power brake"),
    ]
    .into_iter()
    .filter(|(bit, _)| reasons & bit != 0)
    .map(|(_, name)| name)
    .collect()
}

/// NVIDIA's PCI vendor id.
const NVIDIA_VENDOR_ID: u32 = 0x10DE;

/// `nvmlMemory_t`, in bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NvmlMemory {
    pub total: u64,
    pub free: u64,
    pub used: u64,
}

/// A call's answer: [`SUCCESS`], else why (the call and NVML's own text
/// `text` for the code).
pub fn answer(code: i32, call: &str, text: impl FnOnce() -> String) -> Result<(), CardError> {
    match code {
        SUCCESS => Ok(()),
        NOT_SUPPORTED | FUNCTION_NOT_FOUND => Err(CardError::Unsupported(format!(
            "{call}: {} ({code})",
            text()
        ))),
        _ => Err(CardError::Failed(format!("{call}: {} ({code})", text()))),
    }
}

/// Whether `nvmlInit_v2`'s answer means there is no NVIDIA card or driver to
/// speak of, rather than one that failed.
pub fn absent(code: i32) -> bool {
    matches!(code, DRIVER_NOT_LOADED | LIBRARY_NOT_FOUND | GPU_NOT_FOUND)
}

/// The card the compositor runs on, of the NVIDIA cards with
/// `memory_bytes` of video memory each, in NVML's order: the compositor's
/// own rule (`sp_gpu::pick_adapter`, the most video memory), the only one
/// when there is one. Two cards of the same size are told apart by NVML's
/// order here and by DXGI's there, which can differ; no PC of ours has two.
pub fn pick_card(memory_bytes: &[u64]) -> Option<usize> {
    if memory_bytes.len() == 1 {
        return Some(0);
    }
    let cards: Vec<AdapterInfo> = memory_bytes
        .iter()
        .map(|&memory| AdapterInfo {
            name: String::new(),
            vendor_id: NVIDIA_VENDOR_ID,
            device_id: 0,
            dedicated_video_memory: memory,
            software_flag: false,
        })
        .collect();
    pick_adapter(&cards)
}

/// The text in a C buffer NVML filled: up to its first NUL.
pub fn c_text(buffer: &[u8]) -> String {
    let len = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
    String::from_utf8_lossy(&buffer[..len]).into_owned()
}

#[cfg(test)]
#[path = "nvml_tests.rs"]
mod tests;
