//! #376: a presentation item through the real decoder: what comes out from
//! its start point, at its end point, after a seek on either side of it, and
//! in its fades.
//! Frames every 100 ms with one keyframe per `KEY` frames (a seek lands on
//! the keyframe before, like Media Foundation); every sample is 1.0, so a
//! value IS the gain, and a chunk is 2300 samples of mono (47.9 ms, so its
//! own time is rounded down).

use sp_core::presentation_trim::{Part, Trim};

use crate::error::DecoderError;
use crate::split_sync::{MAX_SEEK_DISCARD_FRAMES, SplitSyncedDecoder, Synced};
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
        still: false,
        item: None,
        xfade_ms: 0,
        hold_end: false,
        place: sp_core::fit::Place::Target,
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
    // The keyframe lies at 5 000. The picture of 5 200 is the one on screen
    // at the start point: it goes out, at the start point's time.
    let mut expected = vec![5_250];
    expected.extend((53..71).map(|k| k * 100));
    assert_eq!(pictures, expected);
    assert_eq!(from, Some(5_250), "the first sound is the start point's");
    assert_eq!(sound.len(), 1_850 * 48, "the sound ends at the end point");
}

#[test]
fn the_end_point_fades_over_ten_ms_and_the_rest_is_untouched() {
    let mut dec = item(Some(5_000), Some(7_000));
    dec.seek(5_000).unwrap();
    let (_, _, sound) = rest(&mut dec);
    let n = sound.len();
    assert_eq!(n, 2_000 * 48);
    // The edge at the start is the pacer's (`Pacer::set_cut_edge`).
    assert!(sound[..=n - 480].iter().all(|s| *s == 1.0));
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
    assert_eq!((sound[0], sound[47_999]), (1.0, 1.0));
}

fn playing(part: Part, next_sample: Option<u64>) -> super::Playing {
    super::Playing {
        part,
        file_end_ms: 10_000,
        from_ms: 0,
        reached_end: false,
        ahead: None,
        standing: None,
        next_sample,
    }
}

#[test]
fn a_stereo_frame_fades_as_one_and_is_never_split() {
    let mut playing = playing(part(None, Some(1_001), 0), None);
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

/// The gain at each picture and the samples of a play from `from_ms`.
fn faded(dec: &mut SplitSyncedDecoder, from_ms: u64) -> (Vec<(u64, f32)>, Vec<f32>) {
    dec.seek(from_ms).unwrap();
    let (mut pictures, mut sound) = (vec![], vec![]);
    while let Some((v, audio)) = dec.next_synced().unwrap() {
        assert_eq!(v.data[0], 216, "the producer fades the picture");
        pictures.push((v.timestamp_ms, dec.gain_at(v.timestamp_ms)));
        sound.extend(audio.into_iter().flat_map(|a| a.data));
    }
    (pictures, sound)
}

#[test]
fn picture_and_sound_fade_by_the_same_position() {
    let mut dec = file(100, 50, 10_000);
    dec.set_part(part(Some(2_000), Some(5_000), 1_000));
    let (pictures, sound) = faded(&mut dec, 2_000);
    let at = |k: usize| pictures[k].1;
    assert_eq!((at(0), at(5), at(10)), (0.0, 0.5, 1.0));
    assert_eq!((at(20), at(25)), (1.0, 0.5));
    assert_eq!(sound.len(), 3_000 * 48);
    for (k, (ms, picture)) in pictures.iter().enumerate() {
        let gain = sound[k * 4_800];
        assert!((gain - picture).abs() < 0.000_1, "{ms}: {gain} {picture}");
    }
    assert!(sound[48_000..=96_000].iter().all(|s| *s == 1.0));
    assert!(sound[143_999] < 0.000_1, "silent at the end point");
}

/// #392 gap 5 review: an item that holds its last picture fades its sound
/// out at its end point but never its picture: the picture held is the whole
/// last one, never the fade's near-black one. Its fade-in is as ever.
#[test]
fn a_held_end_keeps_its_picture_whole_while_its_sound_fades_out() {
    let mut dec = file(100, 50, 10_000);
    let held = Part {
        hold_end: true,
        ..part(Some(2_000), Some(5_000), 1_000)
    };
    dec.set_part(held);
    let (pictures, sound) = faded(&mut dec, 2_000);
    let at = |k: usize| pictures[k].1;
    assert_eq!((at(0), at(5), at(10)), (0.0, 0.5, 1.0), "the fade-in");
    assert_eq!((at(20), at(25), at(29)), (1.0, 1.0, 1.0), "no fade-out");
    assert_eq!(dec.gain_at(5_000), 1.0, "the picture held at the end point");
    assert!(
        (sound[25 * 4_800] - 0.5).abs() < 0.000_1,
        "the sound fades out"
    );
    assert!(sound[143_999] < 0.000_1, "silent at the end point");
}

#[test]
fn a_resume_in_the_middle_starts_no_fade_and_one_inside_a_fade_goes_on() {
    let mut dec = file(100, 50, 10_000);
    dec.set_part(part(Some(2_000), Some(5_000), 1_000));
    assert_eq!(faded(&mut dec, 3_500).0[0], (3_500, 1.0));
    let (pictures, sound) = faded(&mut dec, 2_500);
    assert_eq!(pictures[0], (2_500, 0.5), "half way in");
    assert!((sound[0] - 0.5).abs() < 0.001, "{}", sound[0]);
}

#[test]
fn with_no_end_point_the_fade_ends_where_the_file_does() {
    let mut dec = file(100, 50, 10_000);
    dec.set_part(part(None, None, 1_000));
    let (pictures, _) = faded(&mut dec, 8_900);
    assert_eq!(pictures[0], (8_900, 1.0));
    assert!((pictures[10].1 - 0.1).abs() < 0.001);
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
    assert!(pictures.iter().all(|p| p.1 == 1.0));
    assert!(sound.iter().all(|s| *s == 1.0));
}

#[test]
fn a_chunk_is_placed_by_the_count_within_a_ms_and_else_by_its_own_time() {
    // After a chunk to sample 2 300 (47.9 ms), one stamped 47 ms (2 256) goes
    // on at 2 300; one stamped 46 ms (2 208) or 49 (2 352) is counted anew.
    for (stamp, first) in [(47, 2_300), (46, 2_208), (49, 2_352)] {
        let mut playing = playing(part(None, Some(100), 0), Some(2_300));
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

/// A recording of slides: a picture at each of `at`, sound for `audio_ms`.
struct Slides {
    at: Vec<u64>,
    next: usize,
}

impl MediaStream for Slides {
    fn duration_ms(&self) -> u64 {
        self.at.last().map_or(0, |ms| ms + 100)
    }
    fn seek(&mut self, ms: u64) -> Result<(), DecoderError> {
        self.next = self.at.iter().rposition(|at| *at <= ms).unwrap_or(0);
        Ok(())
    }
}

impl VideoStream for Slides {
    fn next_frame(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        let k = self.next;
        self.next += 1;
        Ok(self.at.get(k).map(|ms| DecodedVideoFrame {
            data: vec![k as u8; 12],
            width: 2,
            height: 2,
            stride: 4,
            timestamp_ms: *ms,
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
        (100, 10)
    }
}

fn slides(at: &[u64], audio_ms: u64, part: Option<Part>) -> SplitSyncedDecoder {
    let video = Slides {
        at: at.to_vec(),
        next: 0,
    };
    let audio = Audio {
        samples: audio_ms * 48,
        next: 0,
    };
    let mut dec = SplitSyncedDecoder::with_audio_lead(Box::new(video), Box::new(audio), 250)
        .expect("valid mock readers");
    if let Some(part) = part {
        dec.set_part(part);
    }
    dec
}

/// What goes out of `dec` with the video: each step's time, the slide handed
/// out there (`None`: the last one stands), and the samples so far.
fn steps(dec: &mut SplitSyncedDecoder) -> Vec<(u64, Option<u8>, usize)> {
    let (mut out, mut sound) = (vec![], 0);
    let samples = |audio: &[DecodedAudioFrame]| audio.iter().map(|a| a.data.len()).sum::<usize>();
    loop {
        match dec.next_synced_within(None).unwrap() {
            Synced::Frame(v, audio) => {
                sound += samples(&audio);
                out.push((v.timestamp_ms, Some(v.data[0]), sound));
            }
            Synced::Stands(ms, audio) => {
                sound += samples(&audio);
                out.push((ms, None, sound));
            }
            Synced::Ended => return out,
            Synced::NotReady => panic!("a read with no wait blocks"),
        }
    }
}

#[test]
fn the_slide_on_screen_at_the_start_point_stands_until_the_next_one() {
    let at = [0, 30_000, 60_000];
    let mut dec = slides(&at, 70_000, Some(part(Some(40_000), None, 0)));
    dec.seek(40_000).unwrap();
    let out = steps(&mut dec);
    assert_eq!((out[0].0, out[0].1), (40_000, Some(1)), "the slide of 30 s");
    assert_eq!(out.len(), 201, "a step each 100 ms up to 60 s");
    for (k, (ms, slide, sound)) in out.iter().enumerate() {
        assert_eq!(*ms, 40_000 + k as u64 * 100);
        let expected = match k {
            0 => Some(1),
            200 => Some(2),
            _ => None,
        };
        assert_eq!(*slide, expected, "{ms}");
        // Each step has the sound up to its own time and the lead, within a
        // chunk: never a gap's worth at once.
        let due = (k * 100 + 250) * 48;
        assert!(sound.abs_diff(due) <= CHUNK as usize, "{ms}: {sound}");
    }
}

#[test]
fn a_slide_stands_only_past_half_a_second_and_never_in_a_song() {
    let whole = Some(part(None, None, 1_000));
    let times = |at: &[u64], part| -> Vec<u64> {
        steps(&mut slides(at, 5_000, part))
            .iter()
            .map(|s| s.0)
            .collect()
    };
    assert_eq!(times(&[0, 500], whole), [0, 500]);
    assert_eq!(times(&[0, 501], whole), [0, 100, 200, 300, 400, 500, 501]);
    assert_eq!(times(&[0, 4_000], None), [0, 4_000], "a song, as before");
    // The same from a start point between two slides.
    let mut dec = slides(&[0, 400], 5_000, Some(part(Some(100), None, 0)));
    dec.seek(100).unwrap();
    let from_100: Vec<u64> = steps(&mut dec).iter().map(|s| s.0).collect();
    assert_eq!(from_100, [100, 400]);
    // Two gaps in a row: each is stepped from its own slide.
    let two = times(&[0, 550, 1_150], whole);
    assert_eq!(
        two,
        [
            0, 100, 200, 300, 400, 500, 550, 650, 750, 850, 950, 1_050, 1_150
        ]
    );
}

/// #381: from a start between two pictures the steps count to the next one,
/// which the producer puts on the grid; the first may be a short one.
#[test]
fn a_slide_at_a_start_is_stepped_towards_the_next_one() {
    let from = |start_ms: u64, next_ms: u64| -> Vec<u64> {
        let mut dec = slides(&[0, next_ms], 5_000, Some(part(Some(start_ms), None, 0)));
        dec.seek(start_ms).unwrap();
        steps(&mut dec).iter().map(|s| s.0).collect()
    };
    assert_eq!(from(130, 630), [130, 630], "half a second is no slide");
    assert_eq!(from(130, 631), [130, 131, 231, 331, 431, 531, 631]);
    assert_eq!(from(130, 700), [130, 200, 300, 400, 500, 600, 700]);
}

#[test]
fn the_next_picture_is_known_at_a_start_between_two() {
    let next = |part: Option<Part>, start_ms: u64| -> Vec<Option<u64>> {
        let mut dec = slides(&[0, 400, 800], 5_000, part);
        dec.seek(start_ms).unwrap();
        (0..2)
            .map(|_| {
                let got = dec.next_synced_within(None).unwrap();
                assert!(matches!(got, Synced::Frame(..) | Synced::Ended));
                dec.next_picture_ms()
            })
            .collect()
    };
    let item = |end_ms| Some(part(None, end_ms, 1_000));
    assert_eq!(next(item(None), 130), [Some(400), None]);
    assert_eq!(next(item(None), 400), [None, None], "on a picture");
    assert_eq!(
        next(item(Some(300)), 130),
        [None, None],
        "past the end point"
    );
    assert_eq!(next(None, 130), [None, None], "a song");
}

#[test]
fn a_slide_is_stepped_past_the_sounds_end_too() {
    // A fade may still lie ahead of it.
    let whole = Some(part(None, None, 1_000));
    let out = steps(&mut slides(&[0, 4_000], 1_000, whole));
    assert_eq!(out.len(), 41);
    assert_eq!(out[40].1, Some(1));
}

/// The steps past the video: their times.
fn held(dec: &mut SplitSyncedDecoder) -> Vec<u64> {
    while dec.next_synced().unwrap().is_some() {}
    let mut out = vec![];
    while let Some((ms, _)) = dec.next_held().unwrap() {
        out.push(ms);
    }
    out
}

#[test]
fn an_items_held_picture_goes_on_to_where_it_ends() {
    let last = |at: &[u64], audio_ms, part| held(&mut slides(at, audio_ms, part)).pop();
    let item = |end_ms| Some(part(None, end_ms, 1_000));
    let at = [0, 30_000, 60_000];
    // To the reached end point, the sound as long or over at 40 s.
    assert_eq!(last(&at, 70_000, item(Some(50_000))), Some(49_900));
    assert_eq!(last(&at, 40_000, item(Some(50_000))), Some(49_900));
    // A step 1 ms before the end is the one at it.
    assert_eq!(last(&at, 70_000, item(Some(49_901))), Some(49_800));
    assert_eq!(last(&at, 70_000, item(Some(49_902))), Some(49_900));
    // To the file's own end, the sound's here; an end point before that.
    assert_eq!(last(&[0], 5_000, item(None)), Some(4_900));
    assert_eq!(last(&[0], 5_000, item(Some(3_000))), Some(2_900));
    // The file's end is at most 15 s past its picture's (100 ms).
    assert_eq!(last(&[0], 60_000, item(Some(65_000))), Some(15_000));
    // A song: while there is sound, and 15 s past the last picture.
    assert_eq!(last(&[0], 60_000, None), Some(15_000));
    assert!(last(&[0], 5_000, None) < Some(4_900), "read the lead ahead");
}

#[test]
fn a_seek_forgets_the_slide_that_was_coming() {
    let at = [0, 2_000, 4_000];
    let mut dec = slides(&at, 5_000, Some(part(None, None, 1_000)));
    for _ in 0..3 {
        dec.next_synced_within(None).unwrap(); // 0, then two steps
    }
    dec.seek(2_000).unwrap();
    let out = steps(&mut dec);
    assert_eq!((out[0].0, out[0].1), (2_000, Some(1)));
    assert_eq!((out[1].0, out[1].1), (2_100, None));
    assert_eq!(out.len(), 21);
}

#[test]
fn the_sound_of_a_read_over_a_gap_is_whole() {
    let mut dec = slides(&[0, 4_000], 5_000, Some(part(None, None, 0)));
    let (pictures, _, sound) = rest(&mut dec);
    assert_eq!(pictures, [0, 4_000]);
    assert_eq!(sound.len(), 5_000 * 48);
}

#[test]
fn a_slide_before_a_far_end_point_stands_to_it_with_the_sound() {
    // The last slide before the end point is 20 s older than it.
    let at = [0, 30_000, 60_000];
    let mut dec = slides(&at, 70_000, Some(part(Some(29_000), Some(50_000), 1_000)));
    dec.seek(29_000).unwrap();
    let (pictures, _, sound) = rest(&mut dec);
    assert_eq!(pictures, [29_000, 30_000]);
    assert_eq!(sound.len(), 21_000 * 48, "to the end point");
    assert_eq!(sound[20_000 * 48], 1.0, "full until the fade");
    assert!((sound[20_500 * 48] - 0.5).abs() < 0.001, "half of it");
    assert!(sound[21_000 * 48 - 1] < 0.000_1, "silent at the end");
}

/// A look at an item's search ends with its wait, so a stop or a seek is
/// served in the middle of it; a song's search is one look, as before.
#[test]
fn an_items_search_for_its_start_gives_way_between_looks() {
    use std::time::Duration;
    let looks = |part: Option<Part>| {
        let mut dec = file(100, 100, 10_000);
        if let Some(part) = part {
            dec.set_part(part);
        }
        dec.seek(5_000).unwrap();
        for look in 0..100 {
            match dec.next_synced_within(Some(Duration::ZERO)).unwrap() {
                Synced::NotReady => {}
                Synced::Frame(v, _) => return (look, v.timestamp_ms),
                other => panic!("{other:?}"),
            }
        }
        panic!("no picture in 100 looks");
    };
    assert_eq!(looks(Some(part(Some(5_000), None, 0))), (50, 5_000));
    assert_eq!(looks(Some(part(None, None, 1_000))), (50, 5_000));
    assert_eq!(looks(None), (0, 5_000));
}
