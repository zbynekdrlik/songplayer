//! #376: a presentation item through the real decoder: what comes out from
//! its start point, at its end point, after a seek on either side of it, and
//! in its fades.
//! Frames every 100 ms with one keyframe per `KEY` frames (a seek lands on
//! the keyframe before, like Media Foundation); every sample is 1.0, so a
//! value IS the gain, and a chunk is 2300 samples of mono (47.9 ms, so its
//! own time is rounded down). Every luma byte is 216: 16 + 200 · gain.

use sp_core::presentation_trim::{Part, Trim};

use crate::error::DecoderError;
use crate::split_sync::{MAX_SEEK_DISCARD_FRAMES, SplitSyncedDecoder};
use crate::stream::{AudioStream, FramePoll, MediaStream, VideoStream};
use crate::types::{DecodedAudioFrame, DecodedVideoFrame, PixelFormat};

const CHUNK: u64 = 2300;

struct Video {
    frames: u64,
    key: u64,
    next: u64,
}

impl MediaStream for Video {
    fn duration_ms(&self) -> u64 {
        self.frames * 100
    }
    fn seek(&mut self, ms: u64) -> Result<(), DecoderError> {
        self.next = ms / 100 / self.key * self.key;
        Ok(())
    }
}

impl VideoStream for Video {
    fn next_frame(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        let k = self.next;
        self.next += 1;
        Ok((k < self.frames).then(|| DecodedVideoFrame {
            data: [[216; 8].as_slice(), &[128; 4]].concat(),
            width: 2,
            height: 2,
            stride: 4,
            timestamp_ms: k * 100,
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
        (10, 1)
    }
}

struct Audio {
    samples: u64,
    next: u64,
}

impl MediaStream for Audio {
    fn duration_ms(&self) -> u64 {
        self.samples / 48
    }
    fn seek(&mut self, ms: u64) -> Result<(), DecoderError> {
        self.next = ms * 48;
        Ok(())
    }
}

impl AudioStream for Audio {
    fn next_samples(&mut self) -> Result<Option<DecodedAudioFrame>, DecoderError> {
        let start = self.next;
        self.next = (start + CHUNK).min(self.samples);
        Ok((start < self.next).then(|| DecodedAudioFrame {
            data: vec![1.0; (self.next - start) as usize],
            channels: 1,
            sample_rate: 48_000,
            timestamp_ms: start / 48,
        }))
    }
    fn sample_rate(&self) -> u32 {
        48_000
    }
    fn channels(&self) -> u16 {
        1
    }
}

fn file(frames: u64, key: u64, audio_ms: u64) -> SplitSyncedDecoder {
    SplitSyncedDecoder::with_audio_lead(
        Box::new(Video {
            frames,
            key,
            next: 0,
        }),
        Box::new(Audio {
            samples: audio_ms * 48,
            next: 0,
        }),
        250,
    )
    .expect("valid mock readers")
}

/// A 10 s file played as an item with these points.
fn item(start_ms: Option<u64>, end_ms: Option<u64>) -> SplitSyncedDecoder {
    let mut dec = file(100, 50, 10_000);
    dec.set_part(part(start_ms, end_ms, 0));
    dec
}

fn part(start_ms: Option<u64>, end_ms: Option<u64>, fade_ms: u64) -> Part {
    Part {
        trim: Trim { start_ms, end_ms },
        fade_ms,
    }
}

/// Every picture and sample left, held steps included, as the producer
/// takes them: the pictures' ms, the first sample's ms and the samples.
fn rest(dec: &mut SplitSyncedDecoder) -> (Vec<u64>, Option<u64>, Vec<f32>) {
    let (mut pictures, mut from, mut sound) = (vec![], None, vec![]);
    let mut take = |audio: Vec<DecodedAudioFrame>| {
        for a in audio {
            from = from.or(Some(a.timestamp_ms));
            sound.extend(a.data);
        }
    };
    while let Some((v, audio)) = dec.next_synced().unwrap() {
        pictures.push(v.timestamp_ms);
        take(audio);
    }
    while let Some((_, audio)) = dec.next_held().unwrap() {
        take(audio);
    }
    assert!(dec.audio_ended(), "every sample went out");
    (pictures, from, sound)
}

#[test]
fn an_item_plays_exactly_between_its_points() {
    let mut dec = item(Some(5_250), Some(7_100));
    dec.seek(5_250).unwrap();
    let (pictures, from, sound) = rest(&mut dec);
    // The keyframe lies at 5 000: 5 000 … 5 200 are never handed out.
    assert_eq!(pictures, (53..71).map(|k| k * 100).collect::<Vec<u64>>());
    assert_eq!(from, Some(5_250), "the first sound is the start point's");
    assert_eq!(sound.len(), 1_850 * 48, "the sound ends at the end point");
}

#[test]
fn the_cut_edges_fade_over_ten_ms_and_the_rest_is_untouched() {
    let mut dec = item(Some(5_000), Some(7_000));
    dec.seek(5_000).unwrap();
    let (_, _, sound) = rest(&mut dec);
    let n = sound.len();
    assert_eq!(n, 2_000 * 48);
    assert_eq!((sound[0], sound[120], sound[240]), (0.0, 0.25, 0.5));
    assert!(sound[480..=n - 480].iter().all(|s| *s == 1.0));
    assert_eq!(sound[479], 479.0 / 480.0);
    assert_eq!(sound[n - 479], 479.0 / 480.0);
    assert_eq!((sound[n - 240], sound[n - 1]), (0.5, 1.0 / 480.0));
}

#[test]
fn an_edge_that_is_the_files_own_is_not_faded() {
    let mut from_0 = item(None, Some(1_000));
    let (pictures, _, sound) = rest(&mut from_0);
    assert_eq!(pictures, (0..10).map(|k| k * 100).collect::<Vec<u64>>());
    assert_eq!((sound[0], sound[47_999]), (1.0, 1.0 / 480.0));
    let mut to_the_end = item(Some(9_000), None);
    to_the_end.seek(9_000).unwrap();
    let (pictures, _, sound) = rest(&mut to_the_end);
    assert_eq!(pictures, (90..100).map(|k| k * 100).collect::<Vec<u64>>());
    assert_eq!((sound[0], sound[47_999]), (0.0, 1.0));
}

#[test]
fn a_stereo_frame_fades_as_one_and_is_never_split() {
    let mut playing = super::Playing {
        part: part(None, Some(1_001), 0),
        file_end_ms: 10_000,
        from_ms: 0,
        reached_end: false,
        next_sample: None,
    };
    let cut = playing
        .sound(DecodedAudioFrame {
            data: vec![1.0; 200],
            channels: 2,
            sample_rate: 48_000,
            timestamp_ms: 1_000,
        })
        .expect("1 ms is left");
    assert_eq!(cut.data.len(), 96, "48 stereo frames");
    assert_eq!(playing.next_sample, Some(48_100), "100 frames read");
    assert_eq!((cut.data[0], cut.data[1]), (0.1, 0.1));
    assert_eq!((cut.data[94], cut.data[95]), (1.0 / 480.0, 1.0 / 480.0));
}

#[test]
fn a_seek_past_the_end_point_plays_to_the_files_end_and_one_back_arms_it() {
    let mut dec = item(Some(1_000), Some(7_000));
    assert_eq!(
        dec.video_duration_ms(),
        7_000,
        "#277 measures the end point"
    );
    assert_eq!(dec.duration_ms(), 10_000, "the bar shows the whole file");
    dec.seek(7_000).unwrap();
    assert_eq!(dec.video_duration_ms(), 10_000);
    let (pictures, _, sound) = rest(&mut dec);
    assert_eq!(pictures, (70..100).map(|k| k * 100).collect::<Vec<u64>>());
    assert_eq!(sound.len(), 3_000 * 48);
    dec.seek(500).unwrap();
    let (pictures, from, _) = rest(&mut dec);
    assert_eq!(pictures, (5..70).map(|k| k * 100).collect::<Vec<u64>>());
    assert_eq!(from, Some(500), "from before the start point, by hand");
}

#[test]
fn an_end_point_past_the_picture_holds_it_until_the_end_point() {
    // The sound runs 2 s longer than the picture; the end lies in between.
    let mut dec = file(50, 50, 7_000);
    dec.set_part(part(None, Some(6_000), 0));
    assert_eq!(dec.video_duration_ms(), 5_000, "the picture's own end");
    let (pictures, _, sound) = rest(&mut dec);
    assert_eq!(pictures.len(), 50);
    assert_eq!(sound.len(), 6_000 * 48);
}

#[test]
fn only_a_trimmed_item_searches_past_the_frame_bound_for_its_start() {
    // One keyframe, at 0: the start point lies past the bound.
    let past = u64::from(MAX_SEEK_DISCARD_FRAMES) + 50;
    let first = |part: Option<Part>| {
        let mut dec = file(past + 10, past + 10, 1_000);
        if let Some(part) = part {
            dec.set_part(part);
        }
        dec.seek(past * 100).unwrap();
        dec.next_synced()
            .unwrap()
            .expect("a picture")
            .0
            .timestamp_ms
    };
    assert_eq!(first(Some(part(Some(past * 100), None, 0))), past * 100);
    let gives_up = u64::from(MAX_SEEK_DISCARD_FRAMES) * 100;
    assert_eq!(first(None), gives_up, "a song, as before");
    assert_eq!(first(Some(part(None, None, 1_000))), gives_up, "no points");
}

/// The luma of every picture and the samples of a play from `from_ms`.
fn faded(dec: &mut SplitSyncedDecoder, from_ms: u64) -> (Vec<(u64, u8)>, Vec<f32>) {
    dec.seek(from_ms).unwrap();
    let (mut pictures, mut sound) = (vec![], vec![]);
    while let Some((v, audio)) = dec.next_synced().unwrap() {
        assert_eq!(v.data[..8], [v.data[0]; 8], "the luma rows, padding too");
        assert_eq!(v.data[8..], [128; 4], "grey stays grey");
        pictures.push((v.timestamp_ms, v.data[0]));
        sound.extend(audio.into_iter().flat_map(|a| a.data));
    }
    (pictures, sound)
}

#[test]
fn picture_and_sound_fade_by_the_same_position() {
    let mut dec = file(100, 50, 10_000);
    dec.set_part(part(Some(2_000), Some(5_000), 1_000));
    let (pictures, sound) = faded(&mut dec, 2_000);
    let luma: Vec<u8> = pictures.iter().map(|p| p.1).collect();
    // 16 + 200 · gain in 1/256 steps: black at the start point, a tenth more
    // each picture, full from 3 000 to 4 000, the last one a tenth from black.
    let up = [16, 36, 56, 76, 96, 116, 136, 156, 176, 196];
    assert_eq!(luma[..10], up);
    assert!(luma[10..=20].iter().all(|l| *l == 216));
    let mut down = up;
    down.reverse();
    assert_eq!(luma[21..], down[..9]);
    assert_eq!(sound.len(), 3_000 * 48);
    for (k, (ms, l)) in pictures.iter().enumerate() {
        let gain = sound[k * 4_800];
        let picture = (f32::from(*l) - 16.0) / 200.0;
        assert!((gain - picture).abs() < 0.005, "{ms} ms: {gain} {picture}");
    }
    assert!(sound[48_000..=96_000].iter().all(|s| *s == 1.0));
    assert!(sound[143_999] < 0.000_1, "silent at the end point");
}

#[test]
fn a_resume_in_the_middle_starts_no_fade_and_one_inside_a_fade_goes_on() {
    let mut dec = file(100, 50, 10_000);
    dec.set_part(part(Some(2_000), Some(5_000), 1_000));
    assert_eq!(faded(&mut dec, 3_500).0[0], (3_500, 216));
    let (pictures, sound) = faded(&mut dec, 2_500);
    assert_eq!(pictures[0], (2_500, 116), "half way in");
    assert_eq!(sound[0], 0.0, "no click at the cut");
    assert!((sound[480] - 0.51).abs() < 0.001, "then its gain there");
}

#[test]
fn with_no_end_point_the_fade_ends_where_the_file_does() {
    let mut dec = file(100, 50, 10_000);
    dec.set_part(part(None, None, 1_000));
    let (pictures, _) = faded(&mut dec, 8_900);
    assert_eq!(pictures[0], (8_900, 216));
    assert_eq!(pictures[10], (9_900, 36));
    // The later of sound and picture, the sound up to the held picture's 15 s.
    for (frames, audio_ms, ends) in [
        (100, 9_000, 10_000),
        (100, 12_000, 12_000),
        (100, 60_000, 25_000),
    ] {
        let mut dec = file(frames, 50, audio_ms);
        dec.set_part(part(None, None, 1_000));
        assert_eq!(dec.gain_at(ends - 500), 0.5, "{audio_ms}");
        assert_eq!(dec.gain_at(ends), 0.0, "{audio_ms}");
    }
}

#[test]
fn a_video_of_unknown_length_fades_by_its_sound() {
    let mut dec = file(0, 1, 8_000);
    dec.set_part(part(None, None, 1_000));
    assert_eq!(dec.gain_at(7_500), 0.5);
}

#[test]
fn a_song_is_never_faded() {
    let mut dec = file(100, 50, 10_000);
    assert_eq!((dec.gain_at(0), dec.end_point_ms()), (1.0, None));
    dec.part_seeked(1);
    let (pictures, sound) = faded(&mut dec, 5_000);
    assert!(pictures.iter().all(|p| p.1 == 216));
    assert!(sound.iter().all(|s| *s == 1.0));
}

#[test]
fn a_chunk_is_placed_by_the_count_within_a_ms_and_else_by_its_own_time() {
    // After a chunk to sample 2 300 (47.9 ms), one stamped 47 ms (2 256) goes
    // on at 2 300; one stamped 46 ms (2 208) or 49 (2 352) is counted anew.
    for (stamp, first) in [(47, 2_300), (46, 2_208), (49, 2_352)] {
        let mut playing = super::Playing {
            part: part(None, Some(100), 0),
            file_end_ms: 10_000,
            from_ms: 0,
            reached_end: false,
            next_sample: Some(2_300),
        };
        let chunk = DecodedAudioFrame {
            data: vec![1.0; 9_600],
            channels: 1,
            sample_rate: 48_000,
            timestamp_ms: stamp,
        };
        let cut = playing.sound(chunk).expect("before the end point");
        assert_eq!(cut.data.len(), 4_800 - first, "{stamp}");
        assert_eq!(playing.next_sample, Some(first as u64 + 9_600));
    }
}

#[test]
fn the_end_point_is_reached_by_a_picture_past_it_not_by_the_files_end() {
    let mut dec = item(None, Some(5_000));
    assert!(!dec.reached_end_point());
    rest(&mut dec);
    assert!(dec.reached_end_point());
    dec.seek(6_000).unwrap();
    assert!(!dec.reached_end_point(), "a seek plays again");
    rest(&mut dec);
    assert!(!dec.reached_end_point(), "the file's own end");
    let mut short = file(30, 30, 7_000);
    short.set_part(part(None, Some(5_000), 0));
    rest(&mut short);
    assert!(!short.reached_end_point(), "the picture ended before it");
}

/// A search for the start point that takes over 15 s goes on as long as it
/// finds pictures; a song's fails, as before.
#[test]
fn a_long_search_for_the_start_point_is_no_stall() {
    use std::time::{Duration, Instant};
    let stalled = |trimmed: bool| {
        let mut dec = file(100, 100, 10_000);
        if trimmed {
            dec.set_part(part(Some(5_000), None, 0));
        }
        dec.seek(5_000).unwrap();
        dec.video = Box::new(OneThenWait(Video {
            frames: 100,
            key: 100,
            next: 10,
        }));
        dec.stall_since = Instant::now().checked_sub(Duration::from_secs(20));
        assert!(dec.stall_since.is_some(), "this machine is up 20 s");
        dec.next_synced_within(Some(Duration::ZERO)).is_err()
    };
    assert!(!stalled(true));
    assert!(stalled(false));
}

/// Hands out one picture, then none is ready.
struct OneThenWait(Video);

impl MediaStream for OneThenWait {
    fn duration_ms(&self) -> u64 {
        self.0.duration_ms()
    }
    fn seek(&mut self, ms: u64) -> Result<(), DecoderError> {
        self.0.seek(ms)
    }
}

impl VideoStream for OneThenWait {
    fn next_frame(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        self.0.next_frame()
    }
    fn poll_frame(&mut self, _: std::time::Duration) -> Result<FramePoll, DecoderError> {
        Ok(match self.0.next {
            10 => FramePoll::Ready(self.0.next_frame()?),
            _ => FramePoll::NotReady,
        })
    }
    fn width(&self) -> u32 {
        2
    }
    fn height(&self) -> u32 {
        2
    }
    fn frame_rate(&self) -> (u32, u32) {
        (10, 1)
    }
}
