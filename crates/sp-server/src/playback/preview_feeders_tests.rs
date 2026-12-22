//! The video feeder's steps and the audio feeder's state machine against a fake
//! encoder that reads like ffmpeg: it opens its audio input only after a few
//! pictures, and then reads no more video until it has the audio it wants
//! (#387). Virtual time in 1 ms steps, one thread, nothing sleeps.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::{Error, ErrorKind, Write};
use std::time::{Duration, Instant};

use super::*;
use crate::playback::preview::preview_audio_hold::{AudioHold, AudioWrite};
use crate::playback::preview::preview_stream::{PREVIEW_AUDIO_FRAMES_PER_MS, StreamTap};

/// Pictures ffmpeg probes before it opens the audio input.
const PROBE_PICTURES: u64 = 5;
/// Audio it needs before it writes its init: measured, <= 1050 ms gives none.
const INIT_AUDIO_MS: u64 = 1_300;
/// A write blocked longer than this is a hung encoder.
const HUNG_MS: u64 = 20_000;

/// The fake encoder and the audio feeder on one virtual clock.
struct Encoder {
    base: Instant,
    ms: Cell<u64>,
    media: SharedMediaClock,
    /// The audio feeder once its input is open, and its start (media µs).
    audio: RefCell<Option<(AudioHold, u64)>>,
    audio_frames: Cell<u64>,
    pictures: Cell<u64>,
    /// After how many pictures it reads no video until it has so much more
    /// audio (ms).
    stalls: RefCell<BTreeMap<u64, u64>>,
}

impl Encoder {
    fn new() -> Self {
        let base = Instant::now();
        Self {
            base,
            ms: Cell::new(0),
            media: SharedMediaClock::new(base),
            audio: RefCell::new(None),
            audio_frames: Cell::new(0),
            pictures: Cell::new(0),
            stalls: RefCell::new(BTreeMap::new()),
        }
    }

    fn now(&self) -> Instant {
        self.base + Duration::from_millis(self.ms.get())
    }

    fn audio_ms(&self) -> u64 {
        self.audio_frames.get() / PREVIEW_AUDIO_FRAMES_PER_MS
    }

    /// One millisecond: the audio feeder writes, the init comes once there is
    /// enough of it.
    fn step(&self) {
        self.ms.set(self.ms.get() + 1);
        let media_us = self.media.media_us(self.now());
        let mut audio = self.audio.borrow_mut();
        if audio.is_none() && self.pictures.get() >= PROBE_PICTURES {
            *audio = Some((AudioHold::new(0, 210), media_us));
        }
        if let Some((hold, start_us)) = audio.as_mut() {
            for write in hold.take_writes(media_us - *start_us) {
                let frames = match write {
                    AudioWrite::Silence(n) => n as u64,
                    AudioWrite::Samples(s) => s.len() as u64 / 2,
                };
                self.audio_frames.set(self.audio_frames.get() + frames);
            }
        }
        if self.audio_ms() >= INIT_AUDIO_MS {
            self.media.output(self.now());
        }
    }

    /// Let time pass until it has `audio_ms` of audio, or it hangs.
    fn wait_for_audio(&self, audio_ms: u64) -> std::io::Result<()> {
        let from = self.ms.get();
        while self.audio_ms() < audio_ms {
            if self.ms.get() - from > HUNG_MS {
                return Err(Error::new(ErrorKind::TimedOut, "hung"));
            }
            self.step();
        }
        Ok(())
    }
}

/// Its video socket: a write blocks while the encoder reads no video.
struct VideoSocket<'a>(&'a Encoder);

impl Write for VideoSocket<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let encoder = self.0;
        if encoder.pictures.get() >= PROBE_PICTURES && !encoder.media.has_output() {
            encoder.wait_for_audio(INIT_AUDIO_MS)?;
        }
        let stall = encoder.stalls.borrow_mut().remove(&encoder.pictures.get());
        if let Some(more_ms) = stall {
            encoder.wait_for_audio(encoder.audio_ms() + more_ms)?;
        }
        encoder.pictures.set(encoder.pictures.get() + 1);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Feed a 25 fps source until `end_ms`; it pauses in `pause` (from, to; ms).
/// Returns the most pictures one wake wrote from the resume on (the encoder's
/// own start blocks a write for over a second, whatever is paused later).
fn feed(encoder: &Encoder, pause: (u64, u64), end_ms: u64) -> std::io::Result<u64> {
    let tap = StreamTap::new("fake".into(), 210);
    let mut clock = VideoClock::new();
    let mut next_ms = 0;
    let mut burst = 0;
    while encoder.ms.get() < end_ms {
        let ms = encoder.ms.get();
        if ms >= next_ms {
            next_ms = ms + 40;
            if !(pause.0..pause.1).contains(&ms) {
                let canvas = VideoCanvas {
                    arrival: encoder.now(),
                    nv12: vec![1],
                };
                offer_canvas(tap.shared(), &encoder.media, &mut clock, canvas);
            }
        }
        let before = encoder.pictures.get();
        write_due(
            &mut clock,
            &encoder.media,
            &mut VideoSocket(encoder),
            || encoder.now(),
        )?;
        if ms >= pause.1 {
            burst = burst.max(encoder.pictures.get() - before);
        }
        encoder.step();
    }
    Ok(burst)
}

#[test]
fn an_encoder_that_waits_for_audio_starts_and_gets_over_a_later_stall() {
    // The later stall wants more audio than a clock stopped by the blocked
    // write would ever let the audio feeder write.
    let encoder = Encoder::new();
    encoder.stalls.borrow_mut().insert(100, 1_500);
    feed(&encoder, (0, 0), 10_000).expect("it never hangs");
    assert!(encoder.media.has_output());
    assert!(
        (240..=251).contains(&encoder.pictures.get()),
        "10 s of video: {}",
        encoder.pictures.get()
    );
}

#[test]
fn a_pause_right_after_the_first_pictures_still_gets_an_init() {
    // Five pictures (the last at 160 ms), then nothing.
    let encoder = Encoder::new();
    feed(&encoder, (170, 60_000), 2_000).expect("no write blocks");
    assert_eq!(encoder.pictures.get(), PROBE_PICTURES);
    assert!(
        encoder.media.has_output(),
        "no init: only {} ms of audio",
        encoder.audio_ms()
    );
    // And the resume is no burst of the whole pause: what ran until the init
    // and half a second.
    let encoder = Encoder::new();
    let burst = feed(&encoder, (170, 9_000), 11_000).expect("no write blocks");
    assert!((30..=50).contains(&burst), "{burst} pictures at once");
}

#[test]
fn a_pause_after_the_init_stops_both_inputs() {
    // 5 s of play around a 5 s pause: its half second and the write-ahead are
    // all that is added.
    let encoder = Encoder::new();
    let burst = feed(&encoder, (4_000, 9_000), 10_000).expect("no hang");
    assert!(burst <= 14, "{burst} pictures at once");
    let (pictures, audio_ms) = (encoder.pictures.get(), encoder.audio_ms());
    assert!((130..=140).contains(&pictures), "{pictures} pictures");
    assert!(
        (5_400..=5_900).contains(&audio_ms),
        "{audio_ms} ms of audio"
    );
}

#[test]
fn a_dead_encoder_ends_the_writes() {
    struct Dead;
    impl Write for Dead {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let base = Instant::now();
    let media = SharedMediaClock::new(base);
    let mut clock = VideoClock::new();
    clock.offer(vec![1], 0);
    assert!(write_due(&mut clock, &media, &mut Dead, || base).is_err());
}

#[test]
fn a_canvas_received_late_takes_the_slot_it_was_tapped_for() {
    // Its sound is placed by its own tap time: a feeder that wakes late must
    // not move the picture against it.
    let tap = StreamTap::new("late".into(), 210);
    let base = Instant::now();
    let media = SharedMediaClock::new(base);
    let mut clock = VideoClock::new();
    for ms in [60_000, 60_040] {
        let canvas = VideoCanvas {
            arrival: base + Duration::from_millis(ms),
            nv12: vec![1],
        };
        offer_canvas(tap.shared(), &media, &mut clock, canvas);
        let mut sink = Vec::new();
        write_due(&mut clock, &media, &mut sink, || {
            base + Duration::from_millis(ms + 60)
        })
        .expect("a Vec takes everything");
        assert_eq!(sink.len(), 1, "one picture, no fill");
    }
    assert_eq!(clock.start_us(), Some(60_000_000), "frame 0's own tap time");
}
