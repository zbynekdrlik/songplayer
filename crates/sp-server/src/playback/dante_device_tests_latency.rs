//! #334: the Dante latency an entry asks for, and the one Dante Controller sets.

use super::*;

/// #334: the entry's own latency is the device's Dante latency at every
/// rate, and the whole range the entry takes starts; unset is the stack's.
#[test]
fn an_entrys_latency_is_the_devices_and_moves_its_path() {
    for network_rate in [44_100, 48_000, 88_200, 96_000, 192_000] {
        let with = |latency_ms| DanteParams {
            latency_ms,
            network_rate,
            ..params(Path::new("x"), Ipv4Addr::LOCALHOST)
        };
        let split = |ms| with(ms).config().split().unwrap();
        let own = with(None).config().device().unwrap().latency_ns;
        assert_eq!(own, split(None).latency_ns, "{network_rate}");
        for ms in [
            sp_core::audio_delay::MIN_DANTE_LATENCY_MS,
            25,
            sp_core::audio_delay::MAX_DANTE_LATENCY_MS,
        ] {
            let device = with(Some(ms)).config().device().expect("it starts");
            let want = u64::from(ms) * 1_000_000;
            // Whole samples at the device's rate, rounded up.
            assert!(
                (want..want + 23_000).contains(&device.latency_ns),
                "{network_rate} {ms}: {}",
                device.latency_ns
            );
            let path = split(Some(ms)).tx_handoff_ns + device.latency_ns;
            assert_eq!(
                with(Some(ms)).latency_frames(None),
                path * 48_000 / 1_000_000_000
            );
        }
    }
    let mut entry = OutputEntry::dante(
        "out-4",
        "D",
        DanteDest {
            device: "a".into(),
            ip: "10.0.0.1".into(),
            nic: None,
            latency_ms: Some(25),
        },
    );
    let of = |e: &OutputEntry| DanteParams::for_entry(e, 96_000).unwrap().latency_ms;
    assert_eq!(of(&entry), Some(25));
    entry.dante.as_mut().unwrap().latency_ms = None;
    assert_eq!(of(&entry), None);
    // #382: an adapter's name beside it changes nothing about the latency.
    let dest = entry.dante.as_mut().unwrap();
    (dest.nic, dest.latency_ms) = (Some("Dante70".into()), Some(25));
    assert_eq!(of(&entry), Some(25));
}

/// A latency set in Dante Controller is the device's from then on: read
/// again, told once, and in the frames the output counts with.
#[test]
fn a_latency_dante_controller_sets_is_read_from_the_running_device() {
    let _one = ONE_DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let slot = claim_slot(test_ipv4());
    let p = on_slot(dir.path(), &slot);
    let mut device = DanteDevice::new(p.clone());
    device.open("", [0, 1]).expect("the device set up");
    let (_tx, rx) = rtrb::RingBuffer::new(1 << 12);
    let started = device.start(rx).expect("the device started");
    assert_eq!(
        u64::from(started.output_latency_frames),
        p.latency_frames(None)
    );
    assert!(!device.poll().latencies_changed);
    let media = Arc::clone(device.running.as_ref().unwrap().media());
    media.tx.set_device_latency(25_000_000);
    assert!(device.poll().latencies_changed);
    assert!(!device.poll().latencies_changed, "told once");
    let handoff = p.config().split().unwrap().tx_handoff_ns;
    assert_eq!(
        u64::from(device.output_latency_frames()),
        (handoff + 25_000_000) * 48_000 / 1_000_000_000
    );
    device.close();
    assert_eq!(
        u64::from(device.output_latency_frames()),
        p.latency_frames(None)
    );
}
