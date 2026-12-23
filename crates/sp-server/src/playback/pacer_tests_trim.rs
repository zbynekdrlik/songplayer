//! #376: a trimmed item from the real decoder and producer through the pacer
//! to what each boundary puts out: nothing from before its start point, an
//! end at its end point down the natural path, no early end (#277), no
//! underrun, no click where its sound starts, and a picture that stands.
//! A child of `pacer_tests_song_end.rs`, reusing its 30 fps file
//! (a keyframe every 10th frame) and emit loop; the file is 100 s long, so an
//! end point at 7 s lies far over #277's 10 s before the file's end.

use sp_core::presentation_trim::{Part, Trim};

use sp_decoder::{DecodedVideoFrame, DecoderError, MediaStream, PixelFormat, VideoStream};

use super::{Cmd, End, Played, Producer, Video, dec, enc, play_producer, underruns};
use crate::playback::paced_producer::{DecodeProducer, start_song};

const PART: Part = Part {
    trim: Trim {
        start_ms: Some(5_100),
        end_ms: Some(7_000),
    },
    fade_ms: 0,
    still: false,
    item: None,
    xfade_ms: 0,
    hold_end: false,
    place: sp_core::fit::Place::Target,
};

/// Play the 100 s file as an item with `PART`, from `start_ms`.
fn play_part(start_ms: u64, script: &[(usize, Cmd)]) -> Played {
    let producer = Producer::new(30, 1, 3_000, 4_800_000);
    play_item(producer, (start_ms, PART), script)
}

fn play_item(mut producer: Producer, start: (u64, Part), script: &[(usize, Cmd)]) -> Played {
    let (start_ms, part) = start;
    let asked = (Some(start_ms), part);
    let from = start_song(&mut producer.decoder, asked, 7).expect("the start lands");
    assert_eq!(from, start_ms);
    producer.items = DecodeProducer::new(from);
    producer.start = start;
    play_producer(&mut producer, script)
}

/// The sound of the blocks from `block` on rises from media `ms` on: silence,
/// then every sample in order, the first at 0, full after 10 ms.
fn assert_rises(p: &Played, block: usize, ms: u64) {
    let sound: Vec<f32> = p.rec.blocks[block..]
        .iter()
        .flat_map(|(_, b)| b.clone())
        .collect();
    // The sample at `ms` itself is 0: the first heard one is the next.
    let first = sound.iter().position(|s| *s != 0.0).expect("sound") - 1;
    let media = ms as i64 * 48;
    for (k, got) in sound[first..first + 1_200].iter().enumerate() {
        let gain = (k as f32 / 480.0).min(1.0);
        let wanted = enc(media + k as i64) * gain;
        assert!(
            (got - wanted).abs() <= 0.2,
            "{ms}, sample {k}: {got} {wanted}"
        );
    }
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

/// Pictures lie every 33.3 ms: none is at these starts (5 110 ms had begun at
/// full level, the cut 10 ms gone with the sound before the next picture).
/// #381: the sound waits until the next picture's boundary, 33.3 ms on, is as
/// far away as that picture is.
#[test]
fn a_start_off_the_picture_grid_still_rises_from_silence() {
    for (start_ms, waits) in [
        (5_100, 0), // on a picture
        (5_112, 592),
        (5_120, 976),
        (5_132, 1_552),
        (6_123, 1_120), // 6 133: 10 ms
    ] {
        let p = play_part(start_ms, &[]);
        assert_rises(&p, 0, start_ms);
        // The first sample that rises is 0 too.
        let silent = p.rec.blocks[0].1.iter().take_while(|s| **s == 0.0);
        assert_eq!(silent.count(), waits + 1, "{start_ms}");
        // The picture on screen there: the last one at or before it.
        assert_eq!(u64::from(p.rec.shown[0]), start_ms * 30 / 1000);
        assert_eq!(underruns(&p.pacer), (0, 0, 0, 0), "{start_ms}");
    }
}

#[test]
fn a_seek_off_the_picture_grid_rises_from_silence_too() {
    for (k, to) in [(0, 6_110), (1, 6_120), (2, 50_130), (3, 1_017)] {
        let p = play_part(5_100, &[(10 + k, Cmd::Seek(to)), (40, Cmd::Skip)]);
        assert_rises(&p, 9 + k, to);
    }
}

/// A play from 0:00 and a song start as their file does.
#[test]
fn a_sound_that_was_not_cut_is_not_raised() {
    let whole = Part {
        fade_ms: 0,
        still: false,
        item: None,
        xfade_ms: 0,
        hold_end: false,
        place: sp_core::fit::Place::Target,
        trim: Trim {
            start_ms: None,
            end_ms: Some(1_000),
        },
    };
    let p = play_item(Producer::new(30, 1, 300, 480_000), (0, whole), &[]);
    assert_eq!(p.rec.blocks[0].1[..3], [enc(0), enc(1), enc(2)]);
    let song = [(10, Cmd::Seek(5_000)), (40, Cmd::Skip)];
    let p = play_producer(&mut Producer::new(30, 1, 300, 480_000), &song);
    assert_eq!(p.rec.blocks[9].1[0], enc(240_000));
}

/// A recording of slides: picture `k` (its first bytes) at `0[k]` ms.
struct Slides(Vec<u64>, usize);

impl MediaStream for Slides {
    fn duration_ms(&self) -> u64 {
        self.0.last().map_or(0, |ms| ms + 33)
    }
    fn seek(&mut self, ms: u64) -> Result<(), DecoderError> {
        self.1 = self.0.iter().rposition(|at| *at <= ms).unwrap_or(0);
        Ok(())
    }
}

impl VideoStream for Slides {
    fn next_frame(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        let k = self.1;
        self.1 += 1;
        Ok(self.0.get(k).map(|ms| DecodedVideoFrame {
            data: vec![k as u8 + 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            width: 4,
            height: 2,
            stride: 4,
            timestamp_ms: *ms,
            pixel_format: PixelFormat::Nv12,
            gpu: None,
        }))
    }
    fn width(&self) -> u32 {
        4
    }
    fn height(&self) -> u32 {
        2
    }
    fn frame_rate(&self) -> (u32, u32) {
        (30, 1)
    }
}

fn play_slides(at: &[u64], (start, end, fade_ms): (u64, Option<u64>, u64)) -> Played {
    let part = Part {
        trim: Trim {
            start_ms: Some(start),
            end_ms: end,
        },
        fade_ms,
        still: false,
        item: None,
        xfade_ms: 0,
        hold_end: false,
        place: sp_core::fit::Place::Target,
    };
    let producer = Producer::of(Box::new(Slides(at.to_vec(), 0)), 70_000 * 48);
    play_item(producer, (start, part), &[])
}

/// Slides at 0, 30 and 60 s, played from 40 s: the one of 30 s is up at
/// once and stands 20 s, every sample under it.
#[test]
fn the_slide_at_the_start_point_is_shown_at_once_with_the_sound() {
    let p = play_slides(&[0, 30_000, 60_000], (40_000, Some(62_000), 0));
    assert_rises(&p, 0, 40_000);
    assert!(p.rec.shown[..600].iter().all(|k| *k == 2), "20 s at 30 fps");
    assert!(p.rec.shown[601..].iter().all(|k| *k == 3));
    assert_eq!(sounding(&p), 22_000 * 48 - 1);
    assert_eq!(underruns(&p.pacer), (0, 0, 0, 0));
    assert_eq!(p.pacer.audio_stats().overflows, 0);
}

/// The last slide before the end point of 50 s came at 30 s: it stands to
/// the end point, its sound fading there.
#[test]
fn a_slide_stands_to_a_far_end_point_and_its_sound_fades_there() {
    for start in [29_000, 31_000] {
        let p = play_slides(&[0, 30_000, 60_000], (start, Some(50_000), 1_000));
        let n = (50_000 - start as usize) * 48;
        assert_eq!(sounding(&p), n - 1, "from {start}");
        let sound: Vec<f32> = p.rec.blocks.iter().flat_map(|(_, b)| b.clone()).collect();
        let at = |ms: usize| {
            let media = enc(ms as i64 * 48);
            sound[(ms - start as usize) * 48] / media
        };
        assert_eq!((at(45_400), at(48_999)), (1.0, 1.0), "past the 15 s");
        assert!((at(49_500) - 0.5).abs() < 0.001);
        assert!(sound[n - 1] > 0.0 && sound[n - 1] / enc(50_000 * 48) < 0.000_1);
        assert_eq!(underruns(&p.pacer), (0, 0, 0, 0));
    }
}

/// The picture fades to the very end with the sound, though the sound was
/// read 250 ms ahead: slide 2 (its first byte, black = 16) at the boundaries
/// before an end point, reached or the file's own.
#[test]
fn a_standing_picture_fades_to_the_very_end() {
    let luma = |p: &Played| -> Vec<u16> {
        let shown = &p.rec.shown;
        shown.iter().map(|two| two & 0xff).collect()
    };
    let reached = play_slides(&[0, 30_000, 60_000], (45_000, Some(50_000), 1_000));
    let l = luma(&reached);
    assert_eq!(l.len(), 151, "5 s, and the play-out's one");
    assert_eq!((l[120], l[135], l[149]), (2, 9, 16));
    assert_eq!(reached.end, End::Natural(150));
    assert_eq!(underruns(&reached.pacer), (0, 0, 0, 0));
    // With no end point the file ends at 70 s, its sound's end: slide 3.
    let files_own = play_slides(&[0, 30_000, 60_000], (65_000, None, 1_000));
    let l = luma(&files_own);
    assert_eq!(l.len(), 151);
    assert_eq!((l[120], l[135], l[149]), (3, 10, 16));
    assert_eq!(files_own.end, End::Natural(150));
    assert_eq!(underruns(&files_own.pacer), (0, 0, 0, 0));
}

/// With no picture at or before the start the first one comes later, and the
/// sound rises where it really starts: under that picture.
#[test]
fn the_sound_rises_under_the_files_first_picture() {
    let p = play_slides(&[1_000, 1_033, 1_067], (500, Some(1_500), 0));
    assert_rises(&p, 0, 1_000);
}

/// #378: a photo as the import makes it: ONE picture, 1 fps, a 1 s clip.
struct Photo(bool);

impl MediaStream for Photo {
    fn duration_ms(&self) -> u64 {
        1_000
    }
    fn seek(&mut self, _ms: u64) -> Result<(), DecoderError> {
        self.0 = false;
        Ok(())
    }
}

impl VideoStream for Photo {
    fn next_frame(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        let first = !std::mem::replace(&mut self.0, true);
        Ok(first.then(|| DecodedVideoFrame {
            data: vec![0; 12],
            width: 4,
            height: 2,
            stride: 4,
            timestamp_ms: 0,
            pixel_format: PixelFormat::Nv12,
            gpu: None,
        }))
    }
    fn width(&self) -> u32 {
        4
    }
    fn height(&self) -> u32 {
        2
    }
    fn frame_rate(&self) -> (u32, u32) {
        (1, 1)
    }
}

/// #378: the photo stands to its end point (a 5 s slide, and 60 s: far
/// past #257's 15 s), one boundary a step on the 30 fps grid, its second of
/// sound out once, then the natural end: no underrun, no early end.
#[test]
fn a_photo_stands_on_the_grid_to_its_end_point_and_ends_naturally() {
    for (end_ms, items) in [(5_000, 150), (60_000, 1_800)] {
        let still = Part {
            trim: Trim {
                start_ms: None,
                end_ms: Some(end_ms),
            },
            fade_ms: 0,
            still: true,
            item: None,
            xfade_ms: 0,
            hold_end: false,
            place: sp_core::fit::Place::Target,
        };
        let mut producer = Producer::of(Box::new(Photo(false)), 48_000);
        let (from, part) = (0, still);
        assert_eq!(
            start_song(&mut producer.decoder, (None, part), 7).unwrap(),
            from
        );
        producer.items = DecodeProducer::new(from);
        producer.start = (from, part);
        let p = play_producer(&mut producer, &[]);
        assert_eq!(p.end, End::Natural(items), "{end_ms}");
        assert!(p.rec.shown.iter().all(|k| *k == 0), "{end_ms}: the photo");
        assert_eq!(underruns(&p.pacer), (0, 0, 0, 0), "{end_ms}");
        assert_eq!(p.pacer.audio_stats().overflows, 0);
        let heard = (0..48_000).filter(|s| enc(*s) != 0.0).count();
        assert_eq!(sounding(&p), heard, "{end_ms}: the second, once");
        assert!(producer.items.early_end().is_none(), "{end_ms}");
    }
}

/// #378 box (SNV 11.12.2026, "fotky afrika"): a photo imported BEFORE #378
/// is a 2 h libx264 file, one picture a second, whose B-frames delay the
/// stream by two pictures. The MP4's edit list puts that back (ffmpeg reads
/// `start: 0`, and `start: 2.000000` with `-ignore_editlist 1`); Media
/// Foundation ignores it, so its first picture comes at 2 000 ms, the next
/// at 3 000, while the sound starts at 0.
struct EditListIgnored(Video);

impl MediaStream for EditListIgnored {
    fn duration_ms(&self) -> u64 {
        self.0.duration_ms()
    }
    fn seek(&mut self, ms: u64) -> Result<(), DecoderError> {
        self.0.seek(ms)
    }
}

impl VideoStream for EditListIgnored {
    fn next_frame(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        let frame = self.0.next_frame()?;
        Ok(frame.map(|f| DecodedVideoFrame {
            timestamp_ms: f.timestamp_ms + 2_000,
            ..f
        }))
    }
    fn width(&self) -> u32 {
        self.0.width()
    }
    fn height(&self) -> u32 {
        self.0.height()
    }
    fn frame_rate(&self) -> (u32, u32) {
        self.0.frame_rate()
    }
}

/// #378 box: such a photo in the slideshow (a 5 s slide, a 1 s crossfade)
/// showed nothing for its first 2 s (the starved boundaries, on the box the
/// black standby fill, the trace's `src live=0`), then its pictures for 3 s;
/// the first picture's 2.25 s of sound overflowed the pacer's 2 s cap. Its
/// first picture stands from the item's start: every boundary shows one of
/// its pictures, every sample once, nothing over the cap.
#[test]
fn a_photo_whose_first_picture_comes_late_stands_from_its_start() {
    let slide = Part {
        trim: Trim {
            start_ms: None,
            end_ms: Some(5_000),
        },
        fade_ms: 0,
        still: true,
        item: Some(1),
        xfade_ms: 1_000,
        hold_end: false,
        place: sp_core::fit::Place::Target,
    };
    let video = Video {
        num: 1,
        den: 1,
        next: 0,
        frames: 7_200,
    };
    let mut producer = Producer::of(Box::new(EditListIgnored(video)), 7_200 * 48_000);
    assert_eq!(
        start_song(&mut producer.decoder, (None, slide), 7).unwrap(),
        0
    );
    producer.items = DecodeProducer::new(0);
    producer.start = (0, slide);
    let p = play_producer(&mut producer, &[]);
    assert_eq!(p.end, End::Natural(150));
    // Its 150 boundaries and the play-out's one, each with a picture: the
    // first one from the start (it stands until its own time, 2 000 ms,
    // and on to 3 000), then the next two.
    assert_eq!(p.rec.shown.len(), 151, "a picture every boundary");
    assert!(
        p.rec.shown[..90].iter().all(|k| *k == 0),
        "{:?}",
        p.rec.shown
    );
    assert!(p.rec.shown[90..120].iter().all(|k| *k == 1));
    assert!(p.rec.shown[120..].iter().all(|k| *k == 2));
    // Its sound from 0: every sample once, in order, up to the end point's
    // 10 ms edge fade (whose scaled values no longer decode), then that fade.
    let sound: Vec<f32> = p.rec.blocks.iter().flat_map(|(_, b)| b.clone()).collect();
    for (s, v) in sound[..239_520].iter().enumerate() {
        assert_eq!(dec(*v), Some(s as i64), "sample {s}");
    }
    assert_eq!(sounding(&p), 240_000, "the 5 s, once");
    assert_eq!(p.pacer.audio_stats().overflows, 0, "no 2 s cap overflow");
    assert_eq!(underruns(&p.pacer), (0, 0, 0, 0));
}
