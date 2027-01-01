//! #449: the Dante input, from a block of the media thread to an item's feed.

use std::time::Instant;

use sp_core::ndi_item::NdiItem;

use super::*;

const BOUND: Duration = Duration::from_secs(20);

fn item(dante: bool) -> NdiItem {
    NdiItem {
        dante,
        ..NdiItem::default()
    }
}

fn listener(input: &Arc<DanteIn>, dante: bool) -> (Arc<LiveNdi>, Listening) {
    let live = Arc::new(LiveNdi::new(1, item(dante), None));
    let mut listening = Listening::new(live.clone(), input.clone());
    listening.follow();
    (live, listening)
}

/// What `live` hears until it heard `frames`.
fn heard(live: &LiveNdi, frames: usize) -> Vec<(i64, Vec<f32>)> {
    let end = Instant::now() + BOUND;
    let mut all: Vec<(i64, Vec<f32>)> = Vec::new();
    while all.iter().map(|(_, s)| s.len()).sum::<usize>() < frames * 2 {
        assert!(Instant::now() < end, "not heard: {all:?}");
        all.extend(live.feed().take_sound());
        std::thread::sleep(Duration::from_millis(2));
    }
    all
}

fn until_nobody_reads(input: &DanteIn) {
    let end = Instant::now() + BOUND;
    while input.lock().reads {
        assert!(Instant::now() < end, "the thread stays");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn what_arrives_goes_to_every_item_that_listens_and_to_no_other() {
    let input = Arc::<DanteIn>::default();
    let mut writer = input.writer();
    writer.take(&[0.9; 8], &[0.9; 8]);
    let (first, a) = listener(&input, true);
    let (second, mut b) = listener(&input, true);
    let (other, _c) = listener(&input, false);
    writer.take(&[0.5, 0.25], &[-0.5, -0.25]);
    for live in [&first, &second] {
        let came = heard(live, 2);
        let samples: Vec<f32> = came.iter().flat_map(|(_, s)| s.clone()).collect();
        assert_eq!(samples, [0.5, -0.5, 0.25, -0.25], "nothing old");
        assert_eq!(came[0].0, 0);
    }
    // 480 frames on: 10 ms and the two before.
    writer.take(&[0.1; 480], &[0.1; 480]);
    writer.take(&[0.2; 1], &[0.2; 1]);
    let came = heard(&first, 481);
    assert_eq!(came[0].0, 416);
    assert!(other.feed().take_sound().is_empty());

    // The operator took the Dante sound away from one.
    heard(&second, 481);
    second.set(item(false));
    b.follow();
    writer.take(&[0.3; 4], &[0.3; 4]);
    heard(&first, 4);
    assert!(second.feed().take_sound().is_empty());
    assert!(input.lock().reads);
    drop(a);
    until_nobody_reads(&input);

    // And anew, after the last one went.
    let (live, _d) = listener(&input, true);
    writer.take(&[0.4; 4], &[0.4; 4]);
    assert_eq!(heard(&live, 4)[0].1[0], 0.4);
}

/// A device that starts again brings a new ring; who listens hears it.
#[test]
fn an_item_hears_the_next_device_too() {
    let input = Arc::<DanteIn>::default();
    let (live, _listening) = listener(&input, true);
    let mut writer = input.writer();
    writer.take(&[0.5], &[0.5]);
    heard(&live, 1);
    let mut writer = input.writer();
    writer.take(&[0.25], &[0.25]);
    assert_eq!(heard(&live, 1)[0].1, [0.25, 0.25]);
}

#[test]
fn a_full_ring_drops_whole_frames() {
    let input = DanteIn::default();
    let mut writer = input.writer();
    let (left, right) = (vec![0.5; RING], vec![-0.5; RING]);
    writer.take(&left, &right);
    let sound = input.lock().take();
    assert_eq!(sound.len(), RING);
    assert!(sound.chunks(2).all(|frame| frame == [0.5, -0.5]));
    assert!(input.lock().take().is_empty());
}

#[test]
fn a_subscribed_channel_that_waits_receives_nothing() {
    let channel = |status| RxChannel {
        rx: 1,
        subscription: None,
        status,
        flow: None,
        packets: 0,
        written: 0,
    };
    let receiving = Some(SubStatus::Receiving);
    assert!(any_receives(&[channel(None), channel(receiving)]));
    assert!(!any_receives(&[
        channel(None),
        channel(Some(SubStatus::InProgress))
    ]));
    assert!(!DanteIn::default().receives(), "no device runs");
}

#[test]
fn the_device_and_the_items_share_one_input() {
    assert!(Arc::ptr_eq(global(), global()));
}
