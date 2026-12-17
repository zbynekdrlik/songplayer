//! #378: a photo through the real decoder: its file is ONE picture (at
//! 1 fps, as the import makes it) and one second of silence, and its end
//! point is how long it stands: 2 h with the slideshow off, the slide time
//! with it on. The held picture runs to the end point, the silence ends after
//! its second, and nothing reads as an early end.

use sp_core::presentation_trim::{Part, Trim};

use crate::error::DecoderError;
use crate::split_sync::{SplitSyncedDecoder, Synced};
use crate::stream::{AudioStream, MediaStream, VideoStream};
use crate::types::{DecodedAudioFrame, DecodedVideoFrame, PixelFormat};

/// One picture at 0, 1 fps (its container says 1 s).
struct Photo {
    next: u64,
}

impl MediaStream for Photo {
    fn duration_ms(&self) -> u64 {
        1_000
    }
    fn seek(&mut self, _ms: u64) -> Result<(), DecoderError> {
        self.next = 0;
        Ok(())
    }
}

impl VideoStream for Photo {
    fn next_frame(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        let k = self.next;
        self.next += 1;
        Ok((k == 0).then(|| DecodedVideoFrame {
            data: vec![7; 12],
            width: 2,
            height: 2,
            stride: 4,
            timestamp_ms: 0,
            pixel_format: PixelFormat::Nv12,
            gpu: None,
        }))
    }
    fn width(&self) -> u32 {
        2
    }
    fn height(&self) -> u32 {
        2
    }
    fn frame_rate(&self) -> (u32, u32) {
        (1, 1)
    }
}

/// One second of stereo silence in 1024-frame chunks.
struct Silence {
    next: u64,
}

const SAMPLES: u64 = 48_000;

impl MediaStream for Silence {
    fn duration_ms(&self) -> u64 {
        1_000
    }
    fn seek(&mut self, ms: u64) -> Result<(), DecoderError> {
        self.next = (ms * 48).min(SAMPLES);
        Ok(())
    }
}

impl AudioStream for Silence {
    fn next_samples(&mut self) -> Result<Option<DecodedAudioFrame>, DecoderError> {
        let start = self.next;
        self.next = (start + 1_024).min(SAMPLES);
        Ok((start < self.next).then(|| DecodedAudioFrame {
            data: vec![0.0; ((self.next - start) * 2) as usize],
            channels: 2,
            sample_rate: 48_000,
            timestamp_ms: start / 48,
        }))
    }
    fn sample_rate(&self) -> u32 {
        48_000
    }
    fn channels(&self) -> u16 {
        2
    }
}

fn photo(part: Part) -> SplitSyncedDecoder {
    let video = Box::new(Photo { next: 0 });
    let audio = Box::new(Silence { next: 0 });
    let mut dec = SplitSyncedDecoder::with_audio_lead(video, audio, 250).expect("valid mocks");
    dec.set_part(part);
    dec
}

fn standing(end_ms: Option<u64>, still: bool) -> Part {
    Part {
        trim: Trim {
            start_ms: None,
            end_ms,
        },
        fade_ms: 0,
        still,
        item: None,
        xfade_ms: 0,
        hold_end: false,
        place: sp_core::fit::Place::Target,
    }
}

/// What the producer takes: the pictures' ms, then every held step's ms and
/// the frames of sound that came with each.
fn play(dec: &mut SplitSyncedDecoder) -> (Vec<u64>, Vec<(u64, usize)>) {
    let mut pictures = vec![];
    let mut first_sound = 0;
    while let Some((v, audio)) = dec.next_synced().unwrap() {
        pictures.push(v.timestamp_ms);
        first_sound += audio.iter().map(|a| a.data.len() / 2).sum::<usize>();
    }
    let mut steps = vec![(u64::MAX, first_sound)];
    while let Some((ms, audio)) = dec.next_held().unwrap() {
        steps.push((ms, audio.iter().map(|a| a.data.len() / 2).sum()));
    }
    (pictures, steps)
}

/// Held step `k` at the fallback 30 fps (1 fps is under the held steps'
/// 10 fps floor).
fn step_ms(k: u64) -> u64 {
    k * 1000 / 30
}

#[test]
fn a_photo_stands_to_its_end_point_with_its_second_of_silence() {
    // 5 s (a slide) and 2 h (the slideshow off): the last step is the one
    // before the end point, every sample out exactly once.
    for (end, steps) in [(5_000, 149), (7_200_000, 215_999)] {
        let mut dec = photo(standing(Some(end), true));
        let (pictures, held) = play(&mut dec);
        assert_eq!(pictures, [0], "{end}: one picture");
        let times: Vec<u64> = held[1..].iter().map(|s| s.0).collect();
        assert_eq!(times.len(), steps, "{end}");
        assert_eq!(times[0], step_ms(1));
        assert_eq!(*times.last().unwrap(), step_ms(steps as u64), "{end}");
        assert!(step_ms(steps as u64 + 1) + 1 >= end, "{end}: none at it");
        let sound: usize = held.iter().map(|s| s.1).sum();
        assert_eq!(sound as u64, SAMPLES, "{end}: the second, once");
        // Silence after the sound: no step past 1 s + the lead carries any.
        assert!(
            held[1..]
                .iter()
                .filter(|(ms, _)| *ms > 1_300)
                .all(|(_, n)| *n == 0),
            "{end}"
        );
        assert!(dec.audio_ended());
        // #277: the end point is no early end, and it was never "reached"
        // by a picture (the file has only the one).
        assert_eq!(dec.video_duration_ms(), 1_000);
        assert!(!dec.reached_end_point());
        assert!(dec.next_held().unwrap().is_none(), "over for good");
    }
}

#[test]
fn only_a_photo_holds_past_its_files_end() {
    // The same file as a video item with the same end point: its own end.
    let mut dec = photo(standing(Some(5_000), false));
    let (_, held) = play(&mut dec);
    assert_eq!(held.last().unwrap().0, step_ms(29), "under 1 s");
    // A photo with no end point ends with its file too.
    let mut dec = photo(standing(None, true));
    let (_, held) = play(&mut dec);
    assert_eq!(held.last().unwrap().0, step_ms(29));
}

#[test]
fn a_photo_paused_and_resumed_stands_on_to_its_end_point() {
    // ▶ after a pause at 3 s seeks there: the picture holds from 3 s to 5 s.
    let mut dec = photo(standing(Some(5_000), true));
    dec.seek(3_000).unwrap();
    assert!(dec.next_synced().unwrap().is_none(), "past the picture");
    assert_eq!(
        dec.take_frame_before_end().map(|v| v.data[0]),
        Some(7),
        "the photo to hold"
    );
    let mut times = vec![];
    while let Some((ms, _)) = dec.next_held().unwrap() {
        times.push(ms);
    }
    assert_eq!(times.len(), 60);
    assert_eq!(times[0], 3_000);
    assert_eq!(*times.last().unwrap(), 3_000 + step_ms(59));
}

#[test]
fn a_photo_sought_past_its_end_point_ends_at_once() {
    let mut dec = photo(standing(Some(5_000), true));
    dec.seek(6_000).unwrap();
    assert!(dec.next_synced().unwrap().is_none());
    assert!(dec.next_held().unwrap().is_none(), "no hold for ever");
}

/// #378 box: a photo imported before #378 is a libx264 file whose B-frames
/// delay it by two pictures; Media Foundation ignores the MP4 edit list that
/// puts it back, so its one picture here comes at 2 000 ms.
struct LatePhoto(Photo);

impl MediaStream for LatePhoto {
    fn duration_ms(&self) -> u64 {
        self.0.duration_ms()
    }
    fn seek(&mut self, ms: u64) -> Result<(), DecoderError> {
        self.0.seek(ms)
    }
}

impl VideoStream for LatePhoto {
    fn next_frame(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        let frame = self.0.next_frame()?;
        Ok(frame.map(|f| DecodedVideoFrame {
            timestamp_ms: 2_000,
            ..f
        }))
    }
    fn width(&self) -> u32 {
        2
    }
    fn height(&self) -> u32 {
        2
    }
    fn frame_rate(&self) -> (u32, u32) {
        (1, 1)
    }
}

/// The first answers of the decoder for an item of the late photo: a picture
/// as `(ms, its first byte)`, a standing step as `(ms, 0)`, until the video's
/// end.
fn first_answers(still: bool) -> Vec<(u64, u8)> {
    let video = Box::new(LatePhoto(Photo { next: 0 }));
    let audio = Box::new(Silence { next: 0 });
    let mut dec = SplitSyncedDecoder::with_audio_lead(video, audio, 250).expect("valid mocks");
    dec.set_part(standing(Some(5_000), still));
    let mut answers = vec![];
    for _ in 0..200 {
        match dec.next_synced_within(None).unwrap() {
            Synced::Frame(v, _) => answers.push((v.timestamp_ms, v.data[0])),
            Synced::Stands(ms, _) => answers.push((ms, 0)),
            Synced::Ended | Synced::NotReady => break,
        }
    }
    answers
}

#[test]
fn a_photo_whose_picture_comes_late_shows_it_from_its_start() {
    let answers = first_answers(true);
    // The picture from 0, standing on the 30 fps steps to its own time,
    // then itself at 2 000 ms.
    assert_eq!(answers[0], (0, 7), "the photo at once");
    let steps: Vec<u64> = (1..60).map(step_ms).collect();
    let stood: Vec<u64> = answers[1..60].iter().map(|a| a.0).collect();
    assert_eq!(stood, steps);
    assert_eq!(answers[60..], [(2_000, 7)]);
    // A video item keeps #376's rule: its first picture at its own time.
    assert_eq!(first_answers(false), [(2_000, 7)]);
}

/// #392 gap 3: the decoder hands on the item's placement mode, photo or
/// video alike; a song (no part) has the targets' own rule.
#[test]
fn the_decoder_names_the_item_s_placement() {
    use sp_core::fit::Place;
    for place in [Place::Fit, Place::Fill, Place::Stretch] {
        let still = photo(Part {
            place,
            ..standing(Some(5_000), true)
        });
        assert_eq!(still.place(), place, "a photo");
        let video = photo(Part {
            place,
            ..standing(None, false)
        });
        assert_eq!(video.place(), place, "a video");
    }
    let video = Box::new(Photo { next: 0 });
    let audio = Box::new(Silence { next: 0 });
    let song = SplitSyncedDecoder::with_audio_lead(video, audio, 250).expect("valid mocks");
    assert_eq!(song.place(), Place::Target, "a song");
}
