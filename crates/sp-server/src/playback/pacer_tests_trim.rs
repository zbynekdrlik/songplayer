//! #376: a trimmed item from the real decoder and producer through the pacer
//! to what each boundary puts out: nothing from before its start point, an
//! end at its end point down the natural path, no early end (#277), no
//! underrun. A child of `pacer_tests_song_end.rs`, reusing its 30 fps file
//! (a keyframe every 10th frame) and emit loop; the file is 100 s long, so an
//! end point at 7 s lies far over #277's 10 s before the file's end.

use sp_core::presentation_trim::{Part, Trim};

use super::{Cmd, End, Played, Producer, play_producer, underruns};
use crate::playback::paced_producer::{DecodeProducer, start_song};

const PART: Part = Part {
    trim: Trim {
        start_ms: Some(5_100),
        end_ms: Some(7_000),
    },
    fade_ms: 0,
};

/// Play the 100 s file as an item with `PART`, from `start_ms`.
fn play_part(start_ms: u64, script: &[(usize, Cmd)]) -> Played {
    let mut producer = Producer::new(30, 1, 3_000, 4_800_000);
    let start = (Some(start_ms), PART);
    let from = start_song(&mut producer.decoder, start, 7).expect("the start lands");
    assert_eq!(from, start_ms);
    producer.items = DecodeProducer::new(from);
    play_producer(&mut producer, script)
}

/// Samples that are not silence.
fn sounding(p: &Played) -> usize {
    p.rec
        .blocks
        .iter()
        .flat_map(|(_, b)| b)
        .filter(|s| **s != 0.0)
        .count()
}

#[test]
fn an_item_plays_from_its_start_to_its_end_point_and_ends_naturally() {
    // Frame 153 is at 5 100 ms (its keyframe is 150), frame 209 the last one
    // before 7 000 ms: 57 frames, one per boundary, the first on the first.
    let p = play_part(5_100, &[]);
    assert_eq!(p.end, End::Natural(57));
    assert_eq!(p.rec.shown[..57], (153..210).collect::<Vec<u16>>()[..]);
    assert!(
        p.rec.shown[57..].iter().all(|f| *f == 209),
        "held, then over"
    );
    assert_eq!(underruns(&p.pacer), (0, 0, 0, 0));
    // 1.9 s of sound; the fade-in's first sample is 0.
    assert_eq!(sounding(&p), 1_900 * 48 - 1);
}

#[test]
fn an_item_sought_past_its_end_point_plays_on_and_back_before_it_ends_there() {
    // At b(10) to 50 s (past the end point), at b(400) back to 6 s.
    let script = [(10, Cmd::Seek(50_000)), (400, Cmd::Seek(6_000))];
    let p = play_part(5_100, &script);
    assert_eq!(p.rec.shown[8..10], [161, 1_500]);
    assert_eq!(p.rec.shown[398..400], [1_889, 180], "no end at 7 s");
    assert_eq!(p.end, End::Natural(399 + 30), "frames 180 to 209");
    assert_eq!(underruns(&p.pacer), (0, 0, 0, 0));
}
