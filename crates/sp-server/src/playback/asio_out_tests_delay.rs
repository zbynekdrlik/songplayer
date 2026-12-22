//! #289 step 4: an ASIO / Dante output's delay as the servo's target.

use super::*;
use crate::playback::asio_out::fake::{self, FakeDevice, dvs};
use crate::playback::asio_out::{AsioWorker, Opened};
use crate::playback::asio_state::DeviceEvents;
use crate::playback::audio_out_block::ProgramBlock;
use sp_core::audio_outputs::AsioDest;

const T0: i64 = 17_900_000_000_000_000;
const SLOT: i64 = 333_333;

fn entry(delay_ms: f64) -> OutputEntry {
    let mut e = OutputEntry::asio(
        "out-3",
        "DVS",
        AsioDest {
            driver: "DVS".into(),
            channels: [0, 1],
            loop_check: false,
        },
    );
    e.delay_ms = delay_ms;
    e
}

#[test]
fn the_target_is_the_delay_less_what_is_behind_the_ring() {
    let stamp = OutputDelay::Stamp(84.312);
    assert_eq!(stamp.target_100ns(176_458, 180_000), 666_662);
    // Never under the least one.
    assert_eq!(stamp.target_100ns(800_000, 180_000), 180_000);
    // From before: the two slots + the delay, whatever is behind.
    let old = OutputDelay::HandOff(40.0);
    assert_eq!(old.target_100ns(800_000, 180_000), 1_066_666);
}

#[test]
fn the_ring_has_room_for_whatever_the_target_becomes() {
    assert_eq!(OutputDelay::HandOff(0.0).most_100ns(), 666_666);
    assert_eq!(OutputDelay::HandOff(100.0).most_100ns(), 1_666_666);
    assert_eq!(OutputDelay::Stamp(10.0).most_100ns(), 666_666);
    assert_eq!(OutputDelay::Stamp(90.0).most_100ns(), 900_000);
}

#[test]
fn settling_keeps_the_instant_to_a_thousandth() {
    // out-4 at SNV: the resampler's 2.667 ms and the device's 14.979.
    let beyond = beyond_100ns(128, 719, 48_000.0);
    assert_eq!(beyond, 176_458);
    let settled = OutputDelay::HandOff(0.0).settled(beyond);
    assert_eq!(settled, OutputDelay::Stamp(84.312));
    let moved = settled.target_100ns(beyond, 0) - BASE_LATENCY_100NS;
    assert!(moved.abs() <= 5, "{moved} x 100 ns");
    assert_eq!(settled.settled(beyond), settled);
    assert_eq!(settled.stamp_ms(), Some(84.312));
    assert_eq!(OutputDelay::HandOff(3.0).stamp_ms(), None);
}

#[test]
fn the_least_target_is_the_hold_a_callback_the_guard_and_the_hand_off() {
    // 5 + 1.3333 + 2 + 10 ms.
    assert_eq!(min_target_100ns(64, 48_000.0), 183_333);
    assert_eq!(min_target_100ns(128, 96_000.0), 183_333);
    // Never over what every output held before.
    assert_eq!(min_target_100ns(4_096, 48_000.0), BASE_LATENCY_100NS);
}

/// `n` boundaries from `from`, a slot ahead, the card (128 at 96 kHz)
/// draining in between.
fn run(w: &mut AsioWorker, o: &AsioOut, d: &mut FakeDevice, from: i64, n: i64) {
    for k in from..from + n {
        let block = ProgramBlock {
            due_100ns: T0 + (k + 1) * SLOT,
            samples: Some(vec![0.25; 3200].into()),
            substituted: false,
        };
        w.step(o, d, T0 + k * SLOT, Some(block));
        d.drain(25);
    }
}

/// An old entry settles once the servo measured a window, not before: a
/// device's first word about its latency may still change.
#[test]
fn an_old_entry_settles_after_a_measured_window_and_plays_on() {
    let o = AsioOut::for_entry(&fake::from_before(entry(0.0))).unwrap();
    let mut d = FakeDevice::answering(vec![Ok::<Opened, _>(dvs(96_000.0))]);
    let mut w = AsioWorker::new(T0);
    w.step(&o, &mut d, T0, None);
    run(&mut w, &o, &mut d, 0, 10);
    assert_eq!(o.delay(), OutputDelay::HandOff(0.0));
    assert_eq!(o.snapshot().status.stamp_delay_ms, None);
    // The driver corrects its latency: 128 frames become 1056.
    d.latency = 1_056;
    d.events.push_back(DeviceEvents {
        latencies_changed: true,
        ..DeviceEvents::default()
    });
    run(&mut w, &o, &mut d, 10, 50);
    // 66.6666 + (256 + 1056) / 96.
    assert_eq!(o.delay(), OutputDelay::Stamp(80.333));
    let s = o.snapshot().status;
    assert_eq!(s.stamp_delay_ms, Some(80.333));
    assert!((s.latency_ms - 80.333).abs() < 0.05, "{}", s.latency_ms);
    assert_eq!((s.hard_recentres, s.late_blocks, s.resets), (0, 0, 0));
}

/// The device's own latency changes under a delay from the stamp: the servo
/// takes the difference by its ratio, nothing is cut or inserted.
#[test]
fn a_changed_device_latency_moves_the_target_and_not_the_sound() {
    let o = AsioOut::for_entry(&entry(120.0)).unwrap();
    let mut d = FakeDevice::answering(vec![Ok::<Opened, _>(dvs(96_000.0))]);
    let mut w = AsioWorker::new(T0);
    w.step(&o, &mut d, T0, None);
    run(&mut w, &o, &mut d, 0, 60);
    let before = o.snapshot().status;
    assert!((before.latency_ms - 120.0).abs() < 0.05);
    assert!(before.offset_ms.abs() < 0.05, "{}", before.offset_ms);
    // 10 ms more in the device.
    d.latency += 960;
    d.events.push_back(DeviceEvents {
        latencies_changed: true,
        ..DeviceEvents::default()
    });
    run(&mut w, &o, &mut d, 60, 60);
    let after = o.snapshot().status;
    // It reads late by the 10 ms and the ratio drains them.
    assert!((after.offset_ms - 10.0).abs() < 0.2, "{}", after.offset_ms);
    assert!(after.ppm < before.ppm - 1.0, "{} {}", before.ppm, after.ppm);
    assert_eq!((after.hard_recentres, after.late_blocks), (0, 0));
    assert_eq!(after.stamp_delay_ms, Some(120.0));
}

/// A delay the card cannot play is played at the least one, which the status
/// names: 5 + 1.3333 + 2 + 10 ms, the resampler's 2.6667, the card's 1.3333.
#[test]
fn a_delay_too_short_is_played_at_the_least_one() {
    let o = AsioOut::for_entry(&entry(0.0)).unwrap();
    let mut d = FakeDevice::answering(vec![Ok::<Opened, _>(dvs(96_000.0))]);
    let mut w = AsioWorker::new(T0);
    w.step(&o, &mut d, T0, None);
    run(&mut w, &o, &mut d, 0, 60);
    let s = o.snapshot().status;
    assert_eq!(s.min_delay_ms, Some(22.333));
    assert!((s.latency_ms - 22.333).abs() < 0.05, "{}", s.latency_ms);
    assert_eq!((s.hard_recentres, s.late_blocks, s.underruns), (0, 0, 0));
}

/// #289 review M6: every open names the device's latency beside the one the
/// entry was settled with, so a device that came back with another is seen.
#[test]
fn an_open_names_the_latency_the_delay_was_settled_with() {
    let cap = crate::test_log::Captured::default();
    let _log = tracing::subscriber::set_default(crate::test_log::capturing(&cap));
    let o = AsioOut::for_entry(&fake::from_before(entry(0.0))).unwrap();
    let mut d = FakeDevice::answering(vec![]);
    let mut w = AsioWorker::new(T0);
    w.step(&o, &mut d, T0, None);
    run(&mut w, &o, &mut d, 0, 60);
    d.events.push_back(DeviceEvents {
        reset: true,
        ..DeviceEvents::default()
    });
    d.latency = 960;
    run(&mut w, &o, &mut d, 60, 90);
    let opened = cap.lines_with("opened the driver");
    assert_eq!(opened.len(), 2, "{opened:?}");
    for (line, now, settled) in [
        (
            &opened[0],
            "device_latency_ms=1.333",
            "settled_with_ms=None",
        ),
        (
            &opened[1],
            "device_latency_ms=10",
            "settled_with_ms=Some(1.333)",
        ),
    ] {
        assert!(line.contains(now) && line.contains(settled), "{line}");
    }
    let settled = cap.lines_with("counts from the stamp now");
    assert_eq!(settled.len(), 1);
    assert!(
        settled[0].contains("device_latency_ms=1.333"),
        "{settled:?}"
    );
}
