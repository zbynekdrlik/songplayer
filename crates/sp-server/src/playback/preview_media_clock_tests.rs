//! Unit tests for the preview's media clock (#387), alone and under the two
//! feeders' own state machines. Pure: every time is an explicit value, nothing
//! sleeps.

use std::time::{Duration, Instant};

use super::*;
use crate::playback::preview::preview_audio_hold::{AudioHold, AudioWrite};
use crate::playback::preview::preview_stream::PREVIEW_AUDIO_FRAMES_PER_MS;
use crate::playback::preview::preview_video_clock::{FRAME_US, VideoClock};

/// When the first canvas arrives (µs).
const T0: u64 = 7_000_000;

/// A clock whose first canvas arrived at `T0`, its child already streaming.
fn started() -> MediaClock {
    let mut clock = MediaClock::default();
    assert_eq!(clock.canvas(T0), 0, "the first canvas ends no gap");
    clock.output(T0);
    clock
}

#[test]
fn before_a_canvas_and_in_steady_play_it_is_the_monotonic_clock() {
    let clock = MediaClock::default();
    assert_eq!(clock.media_us(5), 5);
    assert_eq!(clock.media_us(90_000_000), 90_000_000, "no canvas, no gap");
    let mut clock = started();
    for k in 1..=100 {
        assert_eq!(clock.canvas(T0 + k * FRAME_US), 0);
    }
    assert_eq!(clock.media_us(T0 + 1_234_567), T0 + 1_234_567);
    assert_eq!(clock.media_us(T0 - 1_000), T0 - 1_000, "before frame 0");
}

#[test]
fn it_stands_still_half_a_second_into_a_gap_and_runs_on_with_the_next_picture() {
    let mut clock = started();
    assert_eq!(clock.media_us(T0 + 499_999), T0 + 499_999);
    assert_eq!(clock.media_us(T0 + 500_000), T0 + 500_000);
    assert_eq!(clock.media_us(T0 + 500_001), T0 + 500_000, "frozen");
    assert_eq!(clock.media_us(T0 + 4_800_000), T0 + 500_000);

    assert_eq!(clock.canvas(T0 + 4_800_000), 4_300_000, "what was cut");
    assert_eq!(clock.media_us(T0 + 4_800_000), T0 + 500_000);
    assert_eq!(clock.media_us(T0 + 4_840_000), T0 + 540_000);
    // The next freeze counts from this picture.
    assert_eq!(clock.media_us(T0 + 60_000_000), T0 + 1_000_000);
}

#[test]
fn a_gap_of_exactly_the_hold_is_not_cut_and_one_us_more_is() {
    let mut clock = started();
    assert_eq!(clock.canvas(T0 + 500_000), 0);
    assert_eq!(clock.media_us(T0 + 600_000), T0 + 600_000);
    assert_eq!(clock.canvas(T0 + 1_000_001), 1);
    assert_eq!(clock.media_us(T0 + 1_000_001), T0 + 1_000_000);
}

#[test]
fn an_instant_from_before_or_inside_the_cut_gap_keeps_its_place() {
    let mut clock = started();
    clock.canvas(T0 + 4_800_000);
    assert_eq!(clock.media_us(T0 + 100_000), T0 + 100_000, "before it");
    assert_eq!(clock.media_us(T0 + 3_000_000), T0 + 500_000, "inside it");
}

#[test]
fn the_cuts_of_several_gaps_add_up() {
    let mut clock = started();
    assert_eq!(clock.canvas(T0 + 2_500_000), 2_000_000);
    assert_eq!(clock.canvas(T0 + 2_600_000), 0);
    assert_eq!(clock.canvas(T0 + 6_100_000), 3_000_000);
    assert_eq!(clock.media_us(T0 + 6_200_000), T0 + 1_200_000);
    // Between the two gaps: placed by the stretch it belongs to.
    assert_eq!(clock.media_us(T0 + 2_600_000), T0 + 600_000);
    // Never negative, however old the instant.
    let mut late = MediaClock::default();
    late.canvas(1_000);
    late.output(1_000);
    late.canvas(90_000_000);
    late.canvas(180_000_000);
    assert_eq!(late.media_us(0), 0);
}

#[test]
fn a_write_that_blocks_is_no_gap() {
    // ffmpeg reads no video while it probes its audio input: the clock must
    // run, or the audio it waits for is never written.
    let mut clock = started();
    clock.writing();
    assert_eq!(clock.media_us(T0 + 3_000_000), T0 + 3_000_000, "it runs");
    clock.written(T0 + 3_000_000);
    assert_eq!(clock.canvas(T0 + 3_000_100), 0, "nothing was cut");
    // Idle again: the hold counts from the write's end.
    clock.writing();
    clock.written(T0 + 3_400_000);
    assert_eq!(clock.media_us(T0 + 3_900_000), T0 + 3_900_000);
    assert_eq!(clock.media_us(T0 + 9_000_000), T0 + 3_900_000);
}

#[test]
fn it_never_stops_before_the_child_produced_output() {
    // ffmpeg needs over a second of audio before it writes its init. A pause
    // that begins sooner must still give it that much.
    let mut clock = MediaClock::default();
    clock.canvas(T0);
    assert!(!clock.has_output());
    assert_eq!(clock.media_us(T0 + 1_300_000), T0 + 1_300_000, "it runs");
    // The first output starts the hold, without a step back; later output
    // does not extend it.
    clock.output(T0 + 1_300_000);
    assert!(clock.has_output());
    clock.output(T0 + 1_700_000);
    assert_eq!(clock.media_us(T0 + 1_800_000), T0 + 1_800_000);
    assert_eq!(clock.media_us(T0 + 5_000_000), T0 + 1_800_000);
    assert_eq!(clock.canvas(T0 + 5_000_000), 3_200_000);
}

#[test]
fn a_canvas_offered_during_a_write_does_not_move_the_clock_back() {
    // It is stamped when it was tapped, before the write ended.
    let mut clock = started();
    clock.writing();
    clock.written(T0 + 2_000_000);
    assert_eq!(clock.canvas(T0 + 1_200_000), 0);
    assert_eq!(clock.media_us(T0 + 2_400_000), T0 + 2_400_000);
    assert_eq!(clock.media_us(T0 + 9_000_000), T0 + 2_500_000);
}

#[test]
fn the_shared_clock_counts_from_its_base() {
    let base = Instant::now();
    let at = |ms| base + Duration::from_millis(ms);
    let clock = SharedMediaClock::new(base);
    assert_eq!(clock.canvas(at(100)), 0);
    assert!(!clock.has_output());
    clock.output(at(100));
    assert!(clock.has_output());
    clock.writing();
    assert_eq!(clock.media_us(at(2_000)), 2_000_000);
    clock.written(at(300));
    assert_eq!(clock.media_us(at(2_000)), 800_000);
    assert_eq!(clock.canvas(at(2_000)), 1_200_000);
    assert_eq!(clock.media_us(at(2_100)), 900_000);
}

/// What the encoder was given across one pause: both feeders' state machines
/// on one media clock, woken every millisecond.
struct Fed {
    /// The most pictures one wake wrote.
    burst: u64,
    /// Silence written once the last sound before the pause was out (ms).
    silence_ms: u64,
    /// Per picture that reached its slot, in order: its number, its slot's
    /// media time, and where its sound starts on the audio input (ms).
    placed: Vec<(u64, u64, u64)>,
    /// Pictures that reached their slot with none of their sound written.
    mute: Vec<u64>,
    /// Sound dropped by the audio feeder (ms).
    trimmed_ms: u64,
}

const PLAY_MS: u64 = 2_000;

/// 25 fps, each picture with 40 ms of sound marked by its number and offered
/// 210 ms early (the seam lead); 2 s of play, the pause, 2 s of play.
fn feed_across_a_pause(pause_ms: u64) -> Fed {
    let mut media = MediaClock::default();
    let mut video = VideoClock::new();
    let mut audio = AudioHold::new(0, 210);
    let (mut frames, mut sound, mut slots) = (0_u64, Vec::new(), Vec::new());
    let mut fed = Fed {
        burst: 0,
        silence_ms: 0,
        placed: Vec::new(),
        mute: Vec::new(),
        trimmed_ms: 0,
    };
    let mut slot = 0_u64;
    for ms in 0..(2 * PLAY_MS + pause_ms) {
        let now = T0 + ms * 1_000;
        let plays = ms < PLAY_MS || ms >= PLAY_MS + pause_ms;
        let played = if ms < PLAY_MS {
            ms
        } else {
            ms.saturating_sub(pause_ms)
        };
        if plays && played.is_multiple_of(40) {
            let id = played / 40;
            media.canvas(now);
            media.output(now);
            let at = media.media_us(now);
            video.offer(id, at);
            audio.push(at - T0, vec![id as f32; 2 * 1_920]);
        }
        let mut wake = 0;
        while let Some((&id, n)) = video.take_due(media.media_us(now)) {
            slot += n;
            wake += n;
            // The last write of a picture's own slot wins; a fill repeats it.
            if slots.last().is_none_or(|&(last, _)| last != id) {
                slots.push((id, (slot - 1) * FRAME_US / 1_000));
            }
        }
        fed.burst = fed.burst.max(wake);
        for write in audio.take_writes(media.media_us(now) - T0) {
            match write {
                AudioWrite::Silence(n) => {
                    if ms >= PLAY_MS {
                        fed.silence_ms += n as u64 / PREVIEW_AUDIO_FRAMES_PER_MS;
                    }
                    frames += n as u64;
                }
                AudioWrite::Samples(s) => {
                    sound.push((s[0] as u64, frames / PREVIEW_AUDIO_FRAMES_PER_MS));
                    frames += s.len() as u64 / 2;
                }
            }
        }
    }
    for (id, video_ms) in slots {
        match sound.iter().find(|&&(s, _)| s == id) {
            Some(&(_, audio_ms)) => fed.placed.push((id, video_ms, audio_ms)),
            None => fed.mute.push(id),
        }
    }
    fed.trimmed_ms = audio.skipped_frames() / PREVIEW_AUDIO_FRAMES_PER_MS;
    fed
}

#[test]
fn a_pause_reaches_the_encoder_as_half_a_second_whatever_its_length() {
    for pause_ms in [4_800, 15_000, 600_000] {
        let fed = feed_across_a_pause(pause_ms);
        assert!(
            (10..=13).contains(&fed.burst),
            "{pause_ms} ms pause: {} pictures at once",
            fed.burst
        );
        assert!(
            fed.silence_ms <= 750,
            "{pause_ms} ms pause: {} ms of silence",
            fed.silence_ms
        );
    }
}

#[test]
fn picture_and_sound_stay_in_sync_across_a_pause_of_any_length() {
    // (A gap under 150 ms stays inside the audio feeder's jitter band, #184
    // G2: its sound may start that much early.)
    for pause_ms in [0, 300, 700, 4_800, 15_000] {
        let fed = feed_across_a_pause(pause_ms);
        let first_after = PLAY_MS / 40;
        let after = fed.placed.iter().filter(|p| p.0 >= first_after).count();
        assert!(
            after >= 40,
            "{pause_ms} ms pause: {after} pictures after it"
        );
        assert_eq!(fed.mute, [0_u64; 0], "{pause_ms} ms pause: no sound");
        assert_eq!(fed.trimmed_ms, 0, "{pause_ms} ms pause: sound dropped");
        for (id, video_ms, audio_ms) in fed.placed {
            // By design the sound of a picture starts one seam lead (210 ms)
            // after it; a picture lands within half a slot of its time.
            let shift = audio_ms as i64 - video_ms as i64;
            assert!(
                (185..=235).contains(&shift),
                "{pause_ms} ms pause: picture {id} at {video_ms} ms, its sound at {audio_ms} ms"
            );
        }
    }
}
