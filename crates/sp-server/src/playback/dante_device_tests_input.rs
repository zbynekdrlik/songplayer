//! #449: what the device receives, heard by an item: the device subscribed to
//! its own two TX channels, as a music sender patched to it.

use sp_core::ndi_item::NdiItem;

use super::*;
use crate::playback::dante_in::Listening;
use crate::playback::ndi_item::LiveNdi;

#[test]
fn an_item_hears_what_is_patched_to_the_devices_inputs() {
    let _one = ONE_DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let slot = claim_slot(test_ipv4());
    let p = on_slot(dir.path(), &slot);
    let name = p.device.clone();
    let input = Arc::<DanteIn>::default();
    let mut device = DanteDevice::new(p).received_by(input.clone());
    device.open("", [0, 1]).expect("the device set up");
    // What dcontroller's patch is on the PC.
    let config = device.config.take().unwrap();
    device.config = Some(
        config
            .subscribe(1, "01", name.clone())
            .subscribe(2, "02", name),
    );
    let settings = NdiItem {
        dante: true,
        ..NdiItem::default()
    };
    let live = Arc::new(LiveNdi::new(1, settings, None));
    let mut listening = Listening::new(live.clone(), input.clone());
    listening.follow();
    assert!(!input.receives(), "no device runs yet");

    let (mut tx, rx) = rtrb::RingBuffer::new(1 << 14);
    device.start(rx).expect("the device started");
    let end = Instant::now() + BOUND;
    let (mut heard, mut receives) = (false, false);
    while !(heard && receives) {
        assert!(
            Instant::now() < end,
            "heard {heard}, receives {receives}, stack: {:?}",
            device.link.figures()
        );
        while tx.slots() >= 2 {
            tx.push_entire_slice(&[0.5, -0.25]).unwrap();
        }
        heard |= live.feed().take_sound().iter().any(|(_, samples)| {
            let mut frames = samples.chunks(2);
            frames.any(|f| (f[0] - 0.5).abs() < 1e-3 && (f[1] + 0.25).abs() < 1e-3)
        });
        receives |= input.receives();
        std::thread::sleep(Duration::from_millis(2));
    }
    device.close();
    assert!(!input.receives(), "the device is closed");
}
