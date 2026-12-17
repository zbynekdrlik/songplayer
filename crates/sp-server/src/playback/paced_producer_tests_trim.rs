//! #376: where a song just opened starts (`start_song`), with and without an
//! item's points, that #277 measures a trimmed item against its end point,
//! and that a held picture goes on fading. A child of `paced_producer_tests.rs`, over its mocks.

use sp_core::presentation_trim::{Part, Trim};

use super::{decoder, every, items};
use crate::playback::paced_producer::{
    DecodeProducer, QueuedFrame, preroll_is_over, start_song, starts_cut,
};
use crate::playback::pacer::PrerollGate;

fn t(start_ms: Option<u64>, end_ms: Option<u64>) -> Part {
    Part {
        trim: Trim { start_ms, end_ms },
        fade_ms: 0,
        still: false,
        item: None,
        xfade_ms: 0,
        hold_end: false,
        place: sp_core::fit::Place::Target,
    }
}

/// The positions of the items a 30 s file (a picture every 100 ms) gives.
fn positions(start: (Option<u64>, Part), refuse: bool) -> Result<Vec<u64>, String> {
    let ms = every(0, 30_000, 100);
    let mut dec = decoder(&ms, &ms, refuse);
    let from = start_song(&mut dec, start, 7)?;
    let mut p = DecodeProducer::new(from);
    let out = items(&mut p, &mut dec).iter().map(|i| i.1).collect();
    assert_eq!(p.early_end(), None);
    Ok(out)
}

#[test]
fn a_start_the_decoder_refuses_fails_an_item_and_plays_a_song_from_0() {
    let song = positions((Some(20_000), t(None, None)), true).unwrap();
    assert_eq!(song[0], 0, "a song plays from its start, as before (#217)");
    let fade_only = Part {
        fade_ms: 1_000,
        ..Part::default()
    };
    let whole = positions((Some(20_000), fade_only), true).unwrap();
    assert_eq!(whole[0], 0, "an item with no points too");
    let item = positions((Some(20_000), t(Some(20_000), None)), true);
    let why = item.expect_err("nothing from before the start point goes out");
    assert!(
        why.starts_with("the start point 20000 ms was refused"),
        "{why}"
    );
}

#[test]
fn an_item_is_given_out_between_its_points_and_is_no_early_end() {
    // The file runs 23 s past the end point: over #277's 10 s.
    let part = positions((Some(5_000), t(Some(5_000), Some(7_000))), false).unwrap();
    assert_eq!(part, every(5_000, 6_900, 100));
    let from_0 = positions((None, t(None, Some(1_000))), false).unwrap();
    assert_eq!(from_0, every(0, 900, 100));
    let song = positions((Some(29_000), t(None, None)), false).unwrap();
    assert_eq!(song, every(29_000, 30_000, 100));
}

/// The sound outlasts the picture by 1 s and fades to its own end: the held
/// last picture goes on fading with it, each step a darker copy, and the
/// picture held itself stays as it was. A song's tail shares one picture.
#[test]
fn a_held_picture_goes_on_fading_with_the_sound() {
    let play = |fade_ms: u64| {
        let mut dec = decoder(&every(0, 4_000, 100), &every(0, 5_000, 100), false);
        let part = Part {
            fade_ms,
            ..Part::default()
        };
        let from = start_song(&mut dec, (None, part), 7).unwrap();
        items(&mut DecodeProducer::new(from), &mut dec)
    };
    // Frame k's bytes are k + 1: the last one's (4 000 ms, full gain) 41.
    let luma = |fade_ms: u64| -> Vec<(u64, u8)> {
        let tail = play(fade_ms).split_off(40);
        let one = |i: &QueuedFrame| (i.1, i.0.video.expect_cpu()[0]);
        tail.iter().map(one).collect()
    };
    let faded = luma(1_000);
    assert_eq!(faded[0], (4_000, 41));
    assert_eq!(faded[5], (4_500, 29), "half of 41 - 16, rounded up");
    assert_eq!(faded.last().map(|l| l.1 < 21), Some(true), "{faded:?}");
    assert!(luma(0).iter().all(|l| l.1 == 41));
    // The whole picture: 8 luma bytes, then 4 of chroma towards 128.
    let half = &play(1_000)[45].0.video;
    assert_eq!(
        half.expect_cpu()[..],
        [29, 29, 29, 29, 29, 29, 29, 29, 85, 85, 85, 85]
    );
}

/// The picture ends inside the fade, shown at 0.8 (38 of its 43): the step
/// at 0.5 scales the WHOLE picture, so no rounding adds up.
#[test]
fn a_picture_held_inside_the_fade_goes_on_from_its_own_gain() {
    let mut dec = decoder(&every(0, 4_200, 100), &every(0, 5_000, 100), false);
    let part = Part {
        fade_ms: 1_000,
        ..Part::default()
    };
    start_song(&mut dec, (None, part), 7).unwrap();
    let all = items(&mut DecodeProducer::new(0), &mut dec);
    let at = |k: usize| (all[k].1, all[k].0.video.expect_cpu()[0]);
    assert_eq!((at(42), at(45)), ((4_200, 38), (4_500, 30)));
}

/// A recording whose picture stands from 30 s to 60 s, cut at 45 s: it is
/// over at its end point, not an early end (#277).
#[test]
fn a_picture_that_stands_past_the_end_point_is_no_early_end() {
    let mut stands = every(0, 30_000, 100);
    stands.push(60_000);
    let mut dec = decoder(&stands, &every(0, 60_000, 100), false);
    let from = start_song(&mut dec, (None, t(None, Some(45_000))), 7).unwrap();
    let mut p = DecodeProducer::new(from);
    items(&mut p, &mut dec);
    assert_eq!(p.early_end(), None);
}

/// The luma of a picture that stands through the fade-in: brighter with each
/// step, never stuck at the first one's black.
#[test]
fn a_picture_that_stands_through_the_fade_in_gets_brighter() {
    let mut dec = decoder(&[0, 100, 200, 3_000], &every(0, 4_000, 100), false);
    let part = Part {
        fade_ms: 1_000,
        ..t(Some(1_000), None)
    };
    let from = start_song(&mut dec, (Some(1_000), part), 7).unwrap();
    let out = items(&mut DecodeProducer::new(from), &mut dec);
    // The picture of 200 ms: 3 in every byte, black 16, so it FALLS to 3.
    let luma = |ms: u64| {
        let item = out.iter().find(|i| i.1 >= ms).expect("a step");
        item.0.video.expect_cpu()[0]
    };
    assert_eq!((out[0].1, luma(1_000)), (1_000, 16), "black");
    assert!((9..=10).contains(&luma(1_500)), "{}", luma(1_500));
    assert_eq!((luma(2_000), luma(2_900)), (3, 3), "the whole picture");
}

#[test]
fn only_an_item_from_inside_its_file_starts_cut() {
    let item = t(Some(5), None);
    assert!(starts_cut(item, 1));
    assert!(!starts_cut(item, 0));
    assert!(!starts_cut(Part::default(), 5_000), "a song");
}

/// The operator's next command ends an item's pre-roll once it opened, so it
/// is served while the start is still searched for; before that the Play has
/// no answer to give, and a song waits for its picture as before.
#[test]
fn a_command_ends_an_opened_items_preroll_and_no_songs() {
    let item = t(Some(5_000), None);
    for (primed, part, waits, over) in [
        (false, item, false, false),
        (false, item, true, true),
        (true, item, false, true),
        (false, Part::default(), true, false),
        (true, Part::default(), false, true),
    ] {
        assert_eq!(preroll_is_over(primed, part, waits), over);
    }
    let mut gate = PrerollGate::<u32, String>::pending();
    let waits = || preroll_is_over(false, item, true);
    assert!(gate.poll(|| None, waits).is_none(), "not opened yet");
    assert_eq!(gate.poll(|| Some(Ok(7)), waits), Some(Ok(7)));
}

#[test]
fn a_photo_reports_the_time_it_stands_and_anything_else_its_file() {
    use crate::playback::paced_producer::reported_duration_ms;
    let photo = |end_ms| Part {
        still: true,
        ..t(None, end_ms)
    };
    assert_eq!(reported_duration_ms(1_000, &photo(Some(5_000))), 5_000);
    assert_eq!(
        reported_duration_ms(1_000, &photo(Some(7_200_000))),
        7_200_000
    );
    assert_eq!(
        reported_duration_ms(7_200_000, &photo(Some(5_000))),
        7_200_000,
        "an old 2 h file"
    );
    assert_eq!(reported_duration_ms(1_000, &photo(None)), 1_000);
    assert_eq!(
        reported_duration_ms(60_000, &t(Some(1_000), Some(9_000))),
        60_000,
        "an item's end point is no length"
    );
    assert_eq!(reported_duration_ms(60_000, &Part::default()), 60_000);
}

/// #388 / #392 gap 3: an item's pictures carry its mode (`Part::place`) to
/// every target, a photo's and a video's alike, its faded steps (#376) too;
/// a song's are placed by each target's own rule.
#[test]
fn an_item_s_pictures_carry_its_mode_photo_or_video() {
    use sp_core::fit::Place;

    use crate::playback::picture::Picture;
    let modes = [Place::Target, Place::Fit, Place::Fill, Place::Stretch];
    for (still, place) in [false, true]
        .into_iter()
        .flat_map(|s| modes.map(|p| (s, p)))
    {
        let part = Part {
            still,
            fade_ms: 300,
            place,
            ..t(None, Some(1_000))
        };
        let ms = every(0, 2_000, 100);
        let mut dec = decoder(&ms, &ms, false);
        let from = start_song(&mut dec, (None, part), 7).unwrap();
        let mut p = DecodeProducer::new(from);
        let out = items(&mut p, &mut dec);
        assert!(out.len() > 3, "still {still}: {} items", out.len());
        let faded = out
            .iter()
            .filter(|(f, ..)| f.video.cpu().is_some_and(|v| v.gain_q8() < 256));
        assert!(
            faded.count() > 0,
            "still {still}: its fade's steps are among them"
        );
        for (frame, ms, _) in &out {
            let Picture::Cpu(picture) = &frame.video else {
                panic!("a CPU picture");
            };
            assert_eq!(picture.place(), place, "still {still}, at {ms} ms");
        }
    }
}
