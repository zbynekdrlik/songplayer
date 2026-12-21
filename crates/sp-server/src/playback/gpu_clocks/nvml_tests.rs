//! #317: NVML's return codes, structures and the choice of the card.

use super::{
    HW_POWER_BRAKE, HW_SLOWDOWN, HW_THERMAL_SLOWDOWN, NvmlMemory, REASONS_ENTRY_POINTS, SUCCESS,
    SW_POWER_CAP, SW_THERMAL_SLOWDOWN, THROTTLE_REASONS, absent, answer, c_text, pick_card,
    reason_names, throttles,
};
use crate::playback::gpu_clocks::card::CardError;

fn text() -> String {
    "Insufficient Permissions".to_string()
}

#[test]
fn an_answer_names_the_call_and_nvml_s_own_text() {
    assert_eq!(answer(SUCCESS, "nvmlInit_v2", || unreachable!()), Ok(()));
    let call = "nvmlDeviceSetGpuLockedClocks";
    let why = "nvmlDeviceSetGpuLockedClocks: Insufficient Permissions (4)";
    assert_eq!(
        answer(4, call, text),
        Err(CardError::Failed(why.to_string()))
    );
    // The card or the driver does not have it: not a failed session.
    for code in [3, 13] {
        let answer = answer(code, call, || "Not Supported".to_string());
        assert_eq!(
            answer,
            Err(CardError::Unsupported(format!(
                "{call}: Not Supported ({code})"
            )))
        );
    }
}

#[test]
fn no_driver_no_library_and_no_gpu_are_no_nvidia() {
    for code in [9, 12, 28] {
        assert!(absent(code), "{code}");
    }
    for code in [0, 1, 3, 4, 13, 15, 999] {
        assert!(!absent(code), "{code}");
    }
}

#[test]
fn the_card_is_the_one_with_the_most_memory_as_the_compositor_picks_it() {
    const GB: u64 = 1 << 30;
    assert_eq!(pick_card(&[]), None);
    assert_eq!(pick_card(&[8 * GB]), Some(0));
    assert_eq!(pick_card(&[0]), Some(0), "one card: that one");
    assert_eq!(pick_card(&[4 * GB, 8 * GB]), Some(1));
    assert_eq!(pick_card(&[8 * GB, 4 * GB]), Some(0));
    assert_eq!(pick_card(&[8 * GB, 8 * GB]), Some(0), "the first listed");
}

#[test]
fn the_memory_structure_has_the_header_s_layout() {
    assert_eq!(std::mem::size_of::<NvmlMemory>(), 24);
    assert_eq!(std::mem::offset_of!(NvmlMemory, total), 0);
}

#[test]
fn a_c_text_ends_at_its_first_nul() {
    assert_eq!(c_text(b"NVIDIA RTX\0junk\0"), "NVIDIA RTX");
    assert_eq!(c_text(b"no end"), "no end");
    assert_eq!(c_text(b"\0"), "");
}

/// NVML's bits (nvml.h `nvmlClocksEventReasons`): power cap 0x4, hardware
/// slowdown 0x8, thermal 0x20 / 0x40, power brake 0x80 hold the graphics
/// clock down; idle 0x1, application clocks 0x2, sync boost 0x10, display
/// clock 0x100, board limit 0x200 and reliability 0x400 do not.
#[test]
fn only_power_heat_and_slowdowns_are_throttles() {
    let named = SW_POWER_CAP | HW_SLOWDOWN | SW_THERMAL_SLOWDOWN | HW_THERMAL_SLOWDOWN;
    assert_eq!(THROTTLE_REASONS, named | HW_POWER_BRAKE);
    assert_eq!(THROTTLE_REASONS, 0xEC);
    for bit in [0x4, 0x8, 0x20, 0x40, 0x80] {
        assert!(throttles(bit), "{bit:#x}");
        assert!(throttles(bit | 0x1), "{bit:#x} with idle");
    }
    for bit in [0x0, 0x1, 0x2, 0x10, 0x100, 0x200, 0x400] {
        assert!(!throttles(bit), "{bit:#x}");
    }
}

#[test]
fn the_throttle_reasons_are_named() {
    assert_eq!(
        reason_names(0xEC | 0x1),
        [
            "power cap",
            "hardware slowdown",
            "thermal slowdown",
            "hardware thermal slowdown",
            "power brake",
        ]
    );
    assert_eq!(reason_names(0x20), ["thermal slowdown"]);
    assert!(reason_names(0x1).is_empty());
}

/// The current name first, the one older drivers have after it.
#[test]
fn the_reasons_are_asked_by_their_newest_name_first() {
    assert_eq!(
        REASONS_ENTRY_POINTS,
        [
            "nvmlDeviceGetCurrentClocksEventReasons",
            "nvmlDeviceGetCurrentClocksThrottleReasons",
        ]
    );
}
