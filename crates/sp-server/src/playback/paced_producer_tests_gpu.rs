//! #279 P3a: GPU-resident frames through the producer: a frame the reader
//! copied into its pipeline's ring travels as `Picture::Gpu` (the ring
//! frame itself, no bytes); the preview taps get its audio only, a viewer
//! watching then is a counted miss; the frames' kind is reported at the
//! song's first frame and at a change mid-song (a fall back to software).

use std::time::Duration;

use sp_decoder::{
    DecodedVideoFrame, DecoderError, MediaStream, PixelFormat, SplitSyncedDecoder, VideoStream,
};
use sp_gpu::FakeRing;

use super::{Audio, SeekAnswer, Video, every, taps};
use crate::playback::paced_producer::{DecodeProducer, KindChange, to_paced_frame};
use crate::playback::preview::preview_stream::ViewerGuard;

/// [`Video`] whose first `on_gpu` frames lie in ring slots, as a
/// GPU-resident reader hands them over (no bytes, a stride of one chroma
/// row); the rest in CPU memory (its fall back to software).
struct OnGpu {
    frames: Video,
    ring: FakeRing,
    on_gpu: usize,
    handed: usize,
}

impl MediaStream for OnGpu {
    fn duration_ms(&self) -> u64 {
        self.frames.duration_ms()
    }
    fn seek(&mut self, position_ms: u64) -> Result<(), DecoderError> {
        self.frames.seek(position_ms)
    }
}

impl VideoStream for OnGpu {
    fn next_frame(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        let Some(mut frame) = self.frames.next_frame()? else {
            return Ok(None);
        };
        if self.handed < self.on_gpu {
            let slot = self
                .ring
                .frame(frame.width, frame.height, Duration::ZERO)
                .map_err(|e| DecoderError::BufferLock(e.to_string()))?;
            frame.gpu = Some(slot);
            frame.data = Vec::new();
        }
        self.handed += 1;
        Ok(Some(frame))
    }
    fn width(&self) -> u32 {
        self.frames.width()
    }
    fn height(&self) -> u32 {
        self.frames.height()
    }
    fn frame_rate(&self) -> (u32, u32) {
        self.frames.frame_rate()
    }
}

/// A decoder whose first `on_gpu` frames (at 0, 100, 200, 300 ms) lie on
/// the GPU, with a chunk every 100 ms.
fn decoder(on_gpu: usize) -> SplitSyncedDecoder {
    decoder_to(&FakeRing::new(16), on_gpu, 300)
}

/// The same with frames and chunks up to `last_ms`.
fn decoder_to(ring: &FakeRing, on_gpu: usize, last_ms: u64) -> SplitSyncedDecoder {
    SplitSyncedDecoder::new(
        Box::new(OnGpu {
            frames: Video {
                ms: every(0, last_ms, 100),
                next: 0,
                seeks: SeekAnswer::Lands,
            },
            ring: ring.clone(),
            on_gpu,
            handed: 0,
        }),
        Box::new(Audio {
            ms: every(0, last_ms, 100),
            next: 0,
        }),
    )
    .expect("valid mock readers")
}

#[test]
fn a_ring_frame_travels_as_a_gpu_picture() {
    let ring = FakeRing::new(1);
    let slot = ring.frame(4, 2, Duration::ZERO).expect("a free slot");
    let video = DecodedVideoFrame {
        data: Vec::new(),
        width: 4,
        height: 2,
        stride: 4,
        timestamp_ms: 1_400,
        pixel_format: PixelFormat::Nv12,
        gpu: Some(slot.clone()),
    };
    let frame = to_paced_frame(video, Vec::new(), 1_000);
    assert!(
        frame.video.gpu().is_some_and(|g| g.ptr_eq(&slot)),
        "the ring frame itself"
    );
    assert_eq!(frame.video.len(), 0, "no bytes in CPU memory");
    assert_eq!(
        (frame.pts_ns, frame.width, frame.height),
        (400_000_000, 4, 2)
    );
}

#[test]
fn a_change_of_the_kind_is_reported_once() {
    let mut dec = decoder(2);
    let mut p = DecodeProducer::new(0);
    let taps = taps();
    let kind = |gpu, first| {
        let size = (4, 2);
        Some(KindChange { gpu, first, size })
    };
    p.next_item(&mut dec, &taps).unwrap().expect("frame 0");
    assert_eq!(p.take_kind_change(), kind(true, true));
    assert_eq!(p.take_kind_change(), None, "taken once");
    p.next_item(&mut dec, &taps).unwrap().expect("frame 1");
    assert_eq!(p.take_kind_change(), None, "the same kind");
    // The reader fell back to software.
    let (third, _, _) = p.next_item(&mut dec, &taps).unwrap().expect("frame 2");
    assert_eq!(third.video.expect_cpu()[0], 3, "frame 2's bytes");
    assert_eq!(p.take_kind_change(), kind(false, false), "mid-song");
}

/// #279 P3b: what the watched taps of one step got: the middle samples of its
/// pictures (luma, colour), and the first sample of each sound.
type Got = (Vec<(u8, u8)>, Vec<f32>);

/// A song of pictures 0, 100, 200, … ms, `on_gpu` of `pictures` on the GPU,
/// each with a sound that says its time; what a viewer got at each step.
fn watched(ring: &FakeRing, on_gpu: usize, pictures: u64) -> (Vec<Got>, DecodeProducer) {
    let mut dec = decoder_to(ring, on_gpu, (pictures - 1) * 100);
    let mut p = DecodeProducer::new(0);
    let taps = taps();
    let (_viewer, _relay) = ViewerGuard::subscribe(&taps.stream);
    let video = taps.stream.shared().video_receiver();
    let audio = taps.stream.shared().audio_receiver();
    let (middle, colour) = (640 * 180 + 320, 640 * 360 + 640 * 90 + 320);
    let mut steps = Vec::new();
    loop {
        let item = p.next_item(&mut dec, &taps).unwrap();
        let seen = video.try_iter().map(|v| (v.nv12[middle], v.nv12[colour]));
        let heard = audio.try_iter().map(|a| a.samples[0]);
        steps.push((seen.collect(), heard.collect()));
        if item.is_none() {
            return (steps, p);
        }
    }
}

const SMALL: (u8, u8) = (77, 77);

/// #279 P3b: a watched preview gets each GPU picture's small one six pictures
/// later, when the graphics card is done with it, its own sound with it. The
/// first one was written before anybody asked: its sound alone, no miss. What
/// waits at the song's end is handed on.
#[test]
fn a_watched_preview_gets_the_small_pictures_of_gpu_frames() {
    let ring = FakeRing::new(16);
    ring.small_after(6);
    let (steps, p) = watched(&ring, 9, 9);
    for (n, step) in steps[..6].iter().enumerate() {
        assert_eq!(*step, (vec![], vec![]), "step {n}");
    }
    assert_eq!(steps[6], (vec![], vec![0.0]), "not asked for yet");
    assert_eq!(steps[7], (vec![SMALL], vec![100.0]));
    assert_eq!(steps[8], (vec![SMALL], vec![200.0]));
    // The last six are read at once; the graphics card is behind with them.
    let last = vec![300.0, 400.0, 500.0, 600.0, 700.0, 800.0];
    assert_eq!(steps[9], (vec![], last));
    assert_eq!(p.preview_misses(), 6);
    assert_eq!(steps.len(), 10);
}

/// The reader falls back to software: the small pictures still in the line
/// come before the first one from CPU memory.
#[test]
fn a_picture_from_cpu_memory_follows_the_small_ones() {
    let (steps, p) = watched(&FakeRing::new(16), 3, 5);
    let (seen, heard) = &steps[3];
    assert_eq!(*heard, vec![0.0, 100.0, 200.0, 300.0]);
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[..2], [SMALL, SMALL]);
    assert_ne!(seen[2], SMALL, "the CPU picture");
    assert_eq!(steps[4].1, vec![400.0]);
    assert_eq!(p.preview_misses(), 0);
}

/// #279 P3b: a small picture that cannot be read is a miss: no picture, its
/// sound all the same.
#[test]
fn a_small_picture_that_cannot_be_read_is_a_miss() {
    let ring = FakeRing::new(16);
    ring.small_after(1_000);
    let (steps, p) = watched(&ring, 9, 9);
    let seen: usize = steps.iter().map(|(seen, _)| seen.len()).sum();
    let heard: usize = steps.iter().map(|(_, heard)| heard.len()).sum();
    assert_eq!((seen, heard), (0, 9));
    assert_eq!(p.preview_misses(), 8, "the first was not asked for");
}

/// A seek and a viewer who left: what waits is not offered any more.
#[test]
fn a_seek_and_a_viewer_who_left_empty_the_line() {
    let mut dec = decoder(4);
    let mut p = DecodeProducer::new(0);
    let taps = taps();
    let watch = ViewerGuard::subscribe(&taps.stream);
    p.next_item(&mut dec, &taps).unwrap().expect("a frame");
    assert_eq!(p.small.line.len(), 1);
    p.seek(&mut dec, 100, 1, 7);
    assert_eq!(p.small.line.len(), 0);
    p.next_item(&mut dec, &taps).unwrap().expect("a frame");
    assert_eq!(p.small.line.len(), 1);
    drop(watch);
    p.next_item(&mut dec, &taps).unwrap().expect("a frame");
    assert_eq!(p.small.line.len(), 0);
}

/// #279 P3b: a poll of the thumbnail alone asks for the small pictures too.
#[test]
fn the_thumbnail_gets_the_small_pictures_of_gpu_frames() {
    let mut dec = decoder_to(&FakeRing::new(16), 9, 800);
    let mut p = DecodeProducer::new(0);
    let taps = taps();
    assert!(!taps.wants_picture());
    taps.preview.note_viewer_request();
    assert!(taps.wants_picture(), "polled");
    for _ in 0..9 {
        p.next_item(&mut dec, &taps).unwrap().expect("a frame");
    }
    let start = std::time::Instant::now();
    while taps.preview.latest_jpeg().is_none() {
        assert!(start.elapsed() < Duration::from_secs(10), "no thumbnail");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(p.preview_misses(), 0);
}

#[test]
fn gpu_frames_nobody_watches_count_no_miss() {
    let mut dec = decoder(4);
    let mut p = DecodeProducer::new(0);
    let taps = taps();
    assert!(!taps.wants_picture());
    for _ in 0..4 {
        let (item, _, _) = p.next_item(&mut dec, &taps).unwrap().expect("a frame");
        assert!(item.video.gpu().is_some());
    }
    assert_eq!(p.preview_misses(), 0);
    let change = p.take_kind_change().expect("the first frame's kind");
    assert!(change.gpu && change.first);
}

#[test]
fn a_cpu_songs_first_frame_reports_its_kind_too() {
    let mut dec = decoder(0);
    let mut p = DecodeProducer::new(0);
    assert_eq!(p.take_kind_change(), None, "before any frame");
    p.next_item(&mut dec, &taps()).unwrap().expect("frame 0");
    assert_eq!(
        p.take_kind_change(),
        Some(KindChange {
            gpu: false,
            first: true,
            size: (4, 2)
        })
    );
    p.next_item(&mut dec, &taps()).unwrap().expect("frame 1");
    assert_eq!(p.take_kind_change(), None);
}

/// #388 review / #392 gap 3: an item decoded GPU-resident is a ring frame
/// placed by its mode (`GpuFrame::into_placed`), so every target places it
/// as it does the CPU picture of the same item, a photo's and a video's
/// alike; a song's ring frames keep each target's own rule.
#[test]
fn an_item_s_ring_frames_carry_its_mode() {
    use sp_core::fit::Place;
    use sp_core::presentation_trim::Part;

    use crate::playback::paced_producer::start_song;

    for still in [false, true] {
        for place in [Place::Target, Place::Fit, Place::Fill, Place::Stretch] {
            let mut dec = decoder(4);
            let part = Part {
                still,
                place,
                ..Part::default()
            };
            let from = start_song(&mut dec, (None, part), 7).unwrap();
            let mut p = DecodeProducer::new(from);
            for n in 0..4 {
                let (item, _, _) = p.next_item(&mut dec, &taps()).unwrap().expect("a frame");
                let frame = item.video.gpu().expect("a ring frame");
                assert_eq!(frame.place(), place, "still {still}, frame {n}");
            }
        }
    }
}

/// #279 P5: an item that fades (its own fade, #376, or in from black, #392)
/// stays on the graphics card: its ring frames carry, picture by picture, the
/// gain its pictures in RAM are darkened at, the slot itself untouched; a
/// placement stays with it, and the held picture past the fade is whole.
#[test]
fn an_item_s_ring_frames_carry_the_fade_its_ram_pictures_have() {
    use sp_core::fit::Place;
    use sp_core::presentation_trim::Part;

    use crate::playback::paced_producer::start_song;

    let play = |on_gpu: usize, fade_ms: u64, from_black_ms: u64| {
        let mut dec = decoder_to(&FakeRing::new(40), on_gpu, 3_000);
        let part = Part {
            item: Some(3),
            fade_ms,
            place: Place::Fit,
            ..Part::default()
        };
        let from = start_song(&mut dec, (None, part), 7).expect("opens");
        let mut p = DecodeProducer::new(from).fading_in_from_black(from_black_ms);
        super::items(&mut p, &mut dec)
    };
    for (fade_ms, from_black_ms) in [(1_000, 0), (0, 1_000), (1_000, 2_000), (0, 0)] {
        let what = format!("fade {fade_ms}, from black {from_black_ms}");
        let ram: Vec<(u64, u32)> = play(0, fade_ms, from_black_ms)
            .iter()
            .map(|(f, ms, _)| (*ms, f.video.expect_cpu().gain_q8()))
            .collect();
        let card: Vec<(u64, u32)> = play(40, fade_ms, from_black_ms)
            .iter()
            .map(|(f, ms, _)| {
                let frame = f.video.gpu().expect("a ring frame");
                assert_eq!(frame.place(), Place::Fit, "{what}");
                (*ms, frame.gain_q8())
            })
            .collect();
        assert_eq!(card, ram, "{what}");
        assert_eq!(
            ram.iter().any(|&(_, gain)| gain < 256),
            fade_ms + from_black_ms > 0,
            "{what}: {ram:?}"
        );
    }
}

/// #279 P5: the preview's small picture is the slot's, so the producer
/// darkens it by the frame's gain: half way in from black (gain 128) half
/// way to black, whole after the fade.
#[test]
fn a_watched_preview_shows_a_gpu_picture_s_fade() {
    let mut dec = decoder_to(&FakeRing::new(16), 9, 800);
    let mut p = DecodeProducer::new(0).fading_in_from_black(400);
    let taps = taps();
    let (_viewer, _relay) = ViewerGuard::subscribe(&taps.stream);
    let video = taps.stream.shared().video_receiver();
    while p.next_item(&mut dec, &taps).unwrap().is_some() {}
    let (middle, colour) = (640 * 180 + 320, 640 * 360 + 640 * 90 + 320);
    let seen: Vec<(u8, u8)> = video
        .try_iter()
        .map(|v| (v.nv12[middle], v.nv12[colour]))
        .collect();
    // The first picture was not asked for; then gains 64, 128, 192:
    // (77 * 64 + 16 * 192 + 128) >> 8 and (77 * 64 + 128 * 192 + 128) >> 8, ...
    assert_eq!(seen[..4], [(31, 115), (47, 103), (62, 90), SMALL]);
    assert!(seen[3..].iter().all(|&got| got == SMALL), "{seen:?}");
}
