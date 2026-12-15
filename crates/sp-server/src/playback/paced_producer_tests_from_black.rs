//! #392 (SNV walk 15.12.2026): a tap while the program showed black cut the
//! item in at full level, its crossfade set. With no picture to crossfade
//! from (the pacer's `arm_switch`), the item fades in from the black: the
//! producer darkens its first pictures over the item's transition, from
//! where it plays, so every output (MAX, `SP-program`, a program window's
//! Mix, the preview) shows the same fade. A child of `paced_producer_tests.rs`,
//! over its mocks.

use sp_core::presentation_trim::Part;

use super::{decoder, every, items, taps};
use crate::playback::paced_producer::{DecodeProducer, QueuedFrame, fades_its_picture, start_song};

/// An item's position, its picture's first luma byte and first chroma byte.
fn look(item: &QueuedFrame) -> (u64, u8, u8) {
    let bytes = item.0.video.expect_cpu();
    (item.1, bytes[0], bytes[8])
}

/// A 3 s item (a picture every 100 ms, frame k's bytes k + 1) played from
/// its start, its own fade `fade_ms`, fading in from black over
/// `from_black_ms`.
fn play(fade_ms: u64, from_black_ms: u64) -> Vec<QueuedFrame> {
    let mut dec = decoder(&every(0, 3_000, 100), &every(0, 3_000, 100), false);
    let item = Part {
        item: Some(3),
        xfade_ms: 1_000,
        fade_ms,
        ..Part::default()
    };
    let from = start_song(&mut dec, (None, item), 7).expect("opens");
    let mut producer = DecodeProducer::new(from).fading_in_from_black(from_black_ms);
    items(&mut producer, &mut dec)
}

#[test]
fn an_item_from_black_fades_its_picture_in_over_its_transition() {
    let faded = play(0, 1_000);
    let plain = play(0, 0);
    assert_eq!(faded.len(), plain.len());
    assert_eq!(look(&faded[0]), (0, 16, 128), "black at its first picture");
    // Gain 0.5 at 500 ms (frame 5, bytes 6): (6·128 + 16·128 + 128) >> 8
    // and (6·128 + 128·128 + 128) >> 8.
    assert_eq!(look(&faded[5]), (500, 11, 67), "half way");
    assert_eq!(look(&faded[9]).0, 900);
    assert_ne!(
        faded[9].0.video.expect_cpu()[..],
        plain[9].0.video.expect_cpu()[..],
        "still fading at 900 ms"
    );
    for (k, (f, p)) in faded.iter().zip(&plain).enumerate().skip(10) {
        assert_eq!(
            f.0.video.expect_cpu()[..],
            p.0.video.expect_cpu()[..],
            "{k}: the whole picture from 1 s on"
        );
    }
    for (k, (f, p)) in faded.iter().zip(&plain).enumerate() {
        let samples = |i: &QueuedFrame| -> Vec<Vec<f32>> {
            i.0.audio.iter().map(|a| a.data.clone()).collect()
        };
        assert_eq!(samples(f), samples(p), "{k}: the sound untouched");
    }
}

#[test]
fn a_seek_forgets_the_fade_from_black() {
    let mut dec = decoder(&every(0, 3_000, 100), &every(0, 3_000, 100), false);
    let mut producer = DecodeProducer::new(0).fading_in_from_black(1_000);
    let taps = taps();
    let first = producer
        .next_item(&mut dec, &taps)
        .expect("mocks never fail");
    assert_eq!(first.as_ref().map(look), Some((0, 16, 128)), "black");
    producer.seek(&mut dec, 300, 1, 7);
    let after = producer
        .next_item(&mut dec, &taps)
        .expect("mocks never fail");
    assert_eq!(
        after.as_ref().map(look),
        Some((300, 4, 4)),
        "the picture whole: the operator moved on"
    );
}

#[test]
fn the_darker_of_its_own_fade_in_and_the_fade_from_black_rules() {
    // Its own fade-in (#376) darker at 200 ms: 0.2, not 0.2 · 0.4.
    // (3·51 + 16·205 + 128) >> 8 and (3·51 + 128·205 + 128) >> 8.
    assert_eq!(look(&play(1_000, 500)[2]), (200, 13, 103));
    // The fade from black darker at 500 ms: 0.25 against its own 0.5.
    // (6·64 + 16·192 + 128) >> 8 and (6·64 + 128·192 + 128) >> 8.
    assert_eq!(look(&play(1_000, 2_000)[5]), (500, 14, 98));
}

#[test]
fn an_item_that_fades_its_picture_is_decoded_into_ram() {
    let own = Part {
        fade_ms: 1_000,
        ..Part::default()
    };
    assert!(fades_its_picture(&own, 0), "its own fade (#376)");
    assert!(fades_its_picture(&Part::default(), 1_000), "in from black");
    assert!(
        !fades_its_picture(&Part::default(), 0),
        "a song, a photo with no fade"
    );
}

/// #388 review: a darkened picture carries the gain it was darkened at
/// (`SharedFrame::gain_q8`, the fade's weight of 256), so its outputs fade
/// the whole canvas with it (its bars too); a picture not darkened carries
/// none (256), and is the decoded picture itself.
#[test]
fn a_darkened_picture_carries_the_gain_it_was_darkened_at() {
    let gains = |items: &[QueuedFrame]| -> Vec<u32> {
        items
            .iter()
            .map(|i| i.0.video.expect_cpu().gain_q8())
            .collect()
    };
    let faded = gains(&play(0, 1_000));
    assert_eq!(faded[..10], [0, 26, 51, 77, 102, 128, 154, 179, 205, 230]);
    assert!(faded[10..].iter().all(|&g| g == 256), "{faded:?}");
    assert!(gains(&play(0, 0)).iter().all(|&g| g == 256));
}
