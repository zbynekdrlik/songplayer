//! #317: the switch's rule and the status block's wire shape.

use super::{
    GpuClocksState, GpuClocksStatus, SETTING_GPU_CLOCKS_HOLD, gpu_clocks_hold,
    gpu_clocks_hold_to_send,
};

/// OFF unless measured: only an explicit `true` holds the clocks (a PC
/// where nothing is stored, resolume-pp, is never touched).
#[test]
fn the_hold_is_off_unless_the_setting_says_true() {
    assert_eq!(SETTING_GPU_CLOCKS_HOLD, "gpu_clocks_hold");
    assert!(!gpu_clocks_hold(None), "no setting = OFF");
    assert!(gpu_clocks_hold(Some("true")));
    assert!(gpu_clocks_hold(Some(" true\n")), "trimmed");
    assert!(!gpu_clocks_hold(Some("")), "an empty value = OFF");
    assert!(!gpu_clocks_hold(Some("TRUE")), "only the exact word");
    assert!(!gpu_clocks_hold(Some("false")));
    assert!(!gpu_clocks_hold(Some("on")));
}

#[test]
fn the_switch_is_sent_only_when_changed() {
    assert_eq!(gpu_clocks_hold_to_send(None, false), None);
    assert_eq!(gpu_clocks_hold_to_send(Some("true"), true), None);
    assert_eq!(
        gpu_clocks_hold_to_send(None, true),
        Some("true".to_string())
    );
    assert_eq!(
        gpu_clocks_hold_to_send(Some("true"), false),
        Some("false".to_string())
    );
}

#[test]
fn the_status_block_keeps_its_wire_names() {
    let status = GpuClocksStatus {
        enabled: true,
        state: GpuClocksState::HeldPartly,
        graphics_mhz: Some(1785),
        memory_mhz: None,
        running_graphics_mhz: Some(1500),
        running_memory_mhz: Some(405),
        since_ms: Some(1_766_000_000_000),
        error: Some("no memory lock".to_string()),
    };
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        serde_json::json!({
            "enabled": true,
            "state": "held_partly",
            "graphics_mhz": 1785,
            "memory_mhz": null,
            "running_graphics_mhz": 1500,
            "running_memory_mhz": 405,
            "since_ms": 1_766_000_000_000_i64,
            "error": "no memory lock",
        })
    );
    for (state, word) in [
        (GpuClocksState::Off, "off"),
        (GpuClocksState::Idle, "idle"),
        (GpuClocksState::Held, "held"),
        (GpuClocksState::HeldPartly, "held_partly"),
        (GpuClocksState::Throttled, "throttled"),
        (GpuClocksState::Moved, "moved"),
        (GpuClocksState::Refused, "refused"),
        (GpuClocksState::NoNvidia, "no_nvidia"),
    ] {
        assert_eq!(serde_json::to_value(state).unwrap(), word);
    }
}

/// An answer from before #317 (no block, or an empty one) reads as off.
#[test]
fn a_missing_field_reads_as_not_known() {
    let status: GpuClocksStatus = serde_json::from_str("{}").unwrap();
    assert_eq!(status, GpuClocksStatus::default());
    assert_eq!(status.state, GpuClocksState::Off);
    assert!(!status.enabled);
}
