//! #450: the picture and the sound chosen apart, on the bus with its audio
//! side on (production). A's pairs are 4 wide with level 0.1, B's 8 with
//! 0.2, C's 6 with 0.3, so a boundary's width names who was seen and its
//! level who was heard.
//! Wired via `#[cfg(test)] #[path = "program_bus_sound_tests.rs"] mod tests;`.

use std::time::Duration;

use sp_core::config::PROGRAM_BLANK_ID;

use super::super::tests::{MS, SRC_A, SRC_B, SRC_C, b, frame, grace, job};
use super::*;
use crate::playback::program_audio::AudioJob;
use crate::playback::program_bus::{AudioTake, ProgramJob, Take};
use crate::playback::program_transition::{SpecSource, TransitionSpec};

const LEVELS: [(i64, u32, f32); 3] = [(SRC_A, 4, 0.1), (SRC_B, 8, 0.2), (SRC_C, 6, 0.3)];

fn bus() -> ProgramBus {
    let bus = ProgramBus::new().with_audio_ahead(1);
    bus.select_initial(SRC_A, Some("sp-a"));
    bus
}

/// Every source but the `silent` ones offers `ks`.
fn offer(bus: &ProgramBus, ks: std::ops::RangeInclusive<usize>, silent: &[i64]) {
    for k in ks {
        for (pid, width, level) in LEVELS {
            if !silent.contains(&pid) {
                bus.offer(pid, job(width, &frame(width, 2), b(k), level));
            }
        }
    }
}

/// The widths seen, boundary by boundary; 0 = the standby black.
fn seen(bus: &ProgramBus) -> Vec<(i64, u32)> {
    let mut all = Vec::new();
    while let Take::Job(job, _) = bus.take_timeout(Duration::ZERO) {
        let width = match &job {
            ProgramJob::Source(pair) => {
                assert!(pair.audio.is_empty(), "the picture carries no sound");
                pair.width
            }
            _ => 0,
        };
        all.push((job.stamp_100ns(), width));
    }
    all
}

/// The levels heard, boundary by boundary; 0.0 = silence.
fn heard(bus: &ProgramBus) -> Vec<(i64, f32)> {
    let mut all = Vec::new();
    while let AudioTake::Job(job) = bus.take_audio_timeout(Duration::ZERO) {
        let level = match &job {
            AudioJob::Source { audio, .. } => audio[0].data[0],
            _ => 0.0,
        };
        all.push((job.stamp_100ns(), level));
    }
    all
}

fn sound_alone(sound: Option<i64>) -> Change {
    Change {
        picture: None,
        sound,
    }
}

fn picture_with(source: i64, sound: Option<i64>) -> Change {
    Change {
        picture: Some((source, None)),
        sound,
    }
}

#[test]
fn with_no_sound_held_the_sound_is_the_pictures_through_a_cut() {
    let bus = bus();
    offer(&bus, 1..=3, &[]);
    let status = bus.cut(SRC_B, b(3), Some("sp-b"));
    assert_eq!(status.sound_source, Some(SRC_B));
    assert!(!status.sound_held);
    offer(&bus, 4..=6, &[]);
    let (seen, heard) = (seen(&bus), heard(&bus));
    assert_eq!(
        seen.iter().map(|s| s.1).collect::<Vec<_>>(),
        [4, 4, 4, 8, 8, 8]
    );
    assert_eq!(
        heard.iter().map(|h| h.1).collect::<Vec<_>>(),
        [0.1, 0.1, 0.1, 0.2, 0.2, 0.2]
    );
    let stamps = |k: usize| b(k + 1);
    for (k, (s, h)) in seen.iter().zip(&heard).enumerate() {
        assert_eq!((s.0, h.0), (stamps(k), stamps(k)));
    }
}

#[test]
fn the_sound_alone_switches_and_the_picture_stays() {
    let bus = bus();
    offer(&bus, 1..=3, &[]);
    let status = bus.change(sound_alone(Some(SRC_B)), b(3));
    assert_eq!(
        (status.source, status.sound_source),
        (Some(SRC_A), Some(SRC_B))
    );
    assert!(status.sound_held);
    assert_eq!(status.health.cuts, 0, "the picture was not cut");
    offer(&bus, 4..=6, &[]);
    assert!(seen(&bus).iter().all(|s| s.1 == 4), "A is seen throughout");
    assert_eq!(
        heard(&bus).iter().map(|h| h.1).collect::<Vec<_>>(),
        [0.1, 0.1, 0.1, 0.2, 0.2, 0.2]
    );
    // Both are taken from their pipelines, a third is not.
    assert_eq!(
        [SRC_A, SRC_B, SRC_C].map(|pid| (bus.is_candidate(pid), bus.touch(pid, b(7)))),
        [(true, true), (true, true), (false, false)]
    );
    // The held sound stays when the picture is cut, and goes back with it.
    bus.change(picture_with(SRC_C, Some(SRC_B)), b(7));
    offer(&bus, 8..=9, &[]);
    assert_eq!(seen(&bus).last().unwrap().1, 6);
    assert_eq!(heard(&bus).last().unwrap().1, 0.2);
    let status = bus.change(sound_alone(None), b(9));
    assert_eq!(
        (status.source, status.sound_source),
        (Some(SRC_C), Some(SRC_C))
    );
    assert!(!status.sound_held);
    offer(&bus, 10..=11, &[]);
    assert_eq!(heard(&bus).last().unwrap().1, 0.3);
}

#[test]
fn an_offer_answers_for_the_picture_and_else_for_the_sound() {
    let bus = bus();
    let pair = |k| job(8, &frame(8, 2), b(k), 0.2);
    assert_eq!(bus.offer(SRC_B, pair(1)), OfferOutcome::NotOwner);
    bus.change(sound_alone(Some(SRC_B)), b(1));
    assert_eq!(bus.offer(SRC_B, pair(4)), OfferOutcome::Accepted, "heard");
    assert_eq!(bus.offer(SRC_C, pair(4)), OfferOutcome::NotOwner);
    bus.offer(SRC_A, pair(4));
    assert_eq!(bus.offer(SRC_A, pair(4)), OfferOutcome::Late, "seen");
}

#[test]
fn the_sounds_pair_holds_no_picture() {
    let mut pair = job(4, &frame(4, 2), b(1), 0.1);
    let sound = split_sound(&mut pair);
    assert_eq!(sound.video.cpu().map(|bytes| bytes.len()), Some(0));
    assert_eq!((sound.width, sound.height, sound.stride), (0, 0, 0));
    assert_eq!(sound.audio[0].data[0], 0.1);
    assert_eq!((sound.video_tc_100ns, sound.live), (b(1), true));
    assert_eq!(sound.audio_tc_100ns, pair.audio_tc_100ns);
    assert_eq!((pair.width, pair.audio.len()), (4, 0));
}

/// The lost audio the fault ledger counts is the sound source's, whatever
/// the picture does.
#[test]
fn a_loss_is_counted_for_the_source_that_is_heard() {
    let owned = |bus: &ProgramBus| {
        let health = bus.status().health;
        (health.filled_owned, health.resyncs_owned)
    };
    let lost = |silent: i64| {
        let bus = bus();
        offer(&bus, 1..=3, &[]);
        bus.change(sound_alone(Some(SRC_B)), b(3));
        offer(&bus, 4..=6, &[]);
        assert_eq!(owned(&bus), (0, 0));
        offer(&bus, 7..=7, &[silent]);
        offer(&bus, 8..=8, &[]);
        let fills = owned(&bus);
        offer(&bus, 30..=30, &[]);
        (fills, owned(&bus))
    };
    assert_eq!(
        lost(SRC_B),
        ((1, 0), (1, 1)),
        "the sound's source missed one"
    );
    assert_eq!(lost(SRC_A), ((0, 0), (0, 1)), "only the picture's did");
}

/// A stalled sound source goes silent on the sender's wall; the picture
/// goes on. And the other way round.
#[test]
fn a_stalled_source_stops_only_its_own_half() {
    for (stalled, picture, sound) in [(SRC_B, 4, 0.0), (SRC_A, 0, 0.2)] {
        let bus = bus();
        offer(&bus, 1..=3, &[]);
        bus.change(sound_alone(Some(SRC_B)), b(3));
        offer(&bus, 4..=5, &[]);
        seen(&bus);
        heard(&bus);
        offer(&bus, 6..=6, &[stalled]);
        bus.release_due(b(6) + grace() + MS);
        assert_eq!(seen(&bus).first(), Some(&(b(6), picture)), "{stalled}");
        assert_eq!(heard(&bus).first(), Some(&(b(6), sound)), "{stalled}");
    }
}

#[test]
fn a_sound_switch_fades_and_keeps_the_playlist_it_leaves_playing() {
    let fade = TransitionSpec::fade(300, SpecSource::Setting);
    let bus = bus();
    assert!(bus.set_transition(fade));
    assert!(!bus.set_transition(fade), "both have it already");
    offer(&bus, 1..=3, &[]);
    bus.change(sound_alone(Some(SRC_B)), b(3));
    assert!(bus.hold_for(SRC_A).is_some(), "A fades out of the sound");
    assert_eq!(bus.hold_for(SRC_B), None);
    offer(&bus, 4..=20, &[]);
    assert!(
        seen(&bus).iter().all(|s| s.1 == 4),
        "the picture does not fade"
    );
    assert_eq!(heard(&bus).last().unwrap().1, 0.2);
    assert_eq!(bus.hold_for(SRC_A), None, "the fade is over");
    // Both fade out of A at different times: the later end counts.
    bus.change(sound_alone(None), b(20));
    offer(&bus, 21..=40, &[]);
    bus.change(sound_alone(Some(SRC_B)), b(40));
    let sound_end = bus.hold_for(SRC_A);
    offer(&bus, 41..=43, &[]);
    bus.change(picture_with(SRC_C, Some(SRC_B)), b(43));
    let Some(Hold::Until(later)) = bus.hold_for(SRC_A) else {
        panic!("held by the picture's fade")
    };
    assert!(sound_end.is_some_and(|Hold::Until(end)| end < later));
}

#[test]
fn what_is_on_air_names_the_sound_and_what_was_switched() {
    let bus = bus();
    bus.change(sound_alone(Some(SRC_B)), b(1));
    let on_air = bus.on_air_now();
    assert_eq!((on_air.seq, on_air.source), (2, Some(SRC_A)));
    assert_eq!(on_air.scene.as_deref(), Some("sp-a"), "the picture's scene");
    assert_eq!((on_air.sound, on_air.cut_to()), (Some(SRC_B), Some(SRC_B)));
    bus.change(picture_with(PROGRAM_BLANK_ID, Some(SRC_B)), b(1));
    let on_air = bus.on_air_now();
    assert_eq!(on_air.sound_source(), Some(SRC_B), "music under black");
    assert_eq!(on_air.cut_to(), Some(PROGRAM_BLANK_ID));
    bus.change(sound_alone(None), b(1));
    let on_air = bus.on_air_now();
    assert_eq!(
        (on_air.sound_source(), on_air.cut_to()),
        (Some(PROGRAM_BLANK_ID), None)
    );
}

#[test]
fn a_start_restores_the_held_sound_beside_the_picture() {
    let bus = ProgramBus::new().with_audio_ahead(1);
    bus.select_initial_with(SRC_A, None, Some(SRC_B));
    offer(&bus, 1..=2, &[]);
    assert_eq!((seen(&bus)[0].1, heard(&bus)[0].1), (4, 0.2));
    let status = bus.status();
    assert_eq!(
        (status.sound_source, status.sound_held),
        (Some(SRC_B), true)
    );
}

/// The audio jobs dropped behind a stalled audio thread are on the status.
#[test]
fn the_status_carries_the_sounds_dropped_jobs() {
    let bus = bus();
    offer(
        &bus,
        1..=crate::playback::program_bus::PROGRAM_QUEUE_BOUND + 2,
        &[],
    );
    assert_eq!(bus.status().health.audio.coalesced, 2);
}

/// Nobody takes the sound core's boundaries: none of them stays queued, by
/// an offer or by a release.
#[test]
fn the_sound_core_queues_no_picture() {
    let bus = bus();
    offer(&bus, 1..=3, &[]);
    bus.release_due(b(4) + grace() + MS);
    let mut st = bus.lock();
    assert!(st.sound.as_mut().unwrap().take_queued().is_none());
    assert!(st.core.take_queued().is_some(), "the picture's do");
}
