//! #317: the switch's rule and the status block's wire shape.

use super::{
    GpuClocksState, GpuClocksStatus, SETTING_GPU_CLOCKS_HOLD, gpu_clocks_hold,
    gpu_clocks_hold_to_send,
};

#[test]
fn the_hold_is_on_unless_the_setting_says_false() {
    assert_eq!(SETTING_GPU_CLOCKS_HOLD, "gpu_clocks_hold");
    assert!(gpu_clocks_hold(None), "no setting = ON");
    assert!(gpu_clocks_hold(Some("true")));
    assert!(gpu_clocks_hold(Some("")), "an empty value = ON");
    assert!(gpu_clocks_hold(Some("FALSE")), "only the exact word");
    assert!(!gpu_clocks_hold(Some("false")));
    assert!(!gpu_clocks_hold(Some(" false\n")), "trimmed");
}

#[test]
fn the_switch_is_sent_only_when_changed() {
    assert_eq!(gpu_clocks_hold_to_send(None, true), None);
    assert_eq!(gpu_clocks_hold_to_send(Some("false"), false), None);
    assert_eq!(
        gpu_clocks_hold_to_send(None, false),
        Some("false".to_string())
    );
    assert_eq!(
        gpu_clocks_hold_to_send(Some("false"), true),
        Some("true".to_string())
    );
}

#[test]
fn the_status_block_keeps_its_wire_names() {
    let status = GpuClocksStatus {
        enabled: true,
        state: GpuClocksState::HeldPartly,
        graphics_mhz: Some(1785),
        memory_mhz: None,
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
            "since_ms": 1_766_000_000_000_i64,
            "error": "no memory lock",
        })
    );
    for (state, word) in [
        (GpuClocksState::Off, "off"),
        (GpuClocksState::Idle, "idle"),
        (GpuClocksState::Held, "held"),
        (GpuClocksState::HeldPartly, "held_partly"),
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
