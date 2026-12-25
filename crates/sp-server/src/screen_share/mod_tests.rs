use std::time::Duration;

use sp_core::config::{PROGRAM_SHARE_ID, PROGRAM_SHARE_LABEL};
use sp_core::screen_share::{
    AudioHello, Hello, STATE_BUFFERING, STATE_IDLE, STATE_PLAYING, VideoHello,
};

use super::video::{AccessUnit, VideoQueue};
use super::{DEFAULT_RATE, InputFigures, ShareShared};

/// What `f` logs on this thread.
pub(crate) fn logged(f: impl FnOnce()) -> String {
    let log = crate::test_log::Captured::default();
    tracing::subscriber::with_default(crate::test_log::capturing(&log), f);
    log.text()
}

pub(crate) fn hello(name: &str, rate: Option<u32>) -> Hello {
    Hello {
        kind: "hello".into(),
        name: name.into(),
        video: VideoHello {
            codec: "avc1.42E028".into(),
            width: 1920,
            height: 1080,
        },
        audio: rate.map(|rate| AudioHello { rate, channels: 2 }),
    }
}

fn key(ts_us: i64) -> AccessUnit {
    AccessUnit {
        key: true,
        ts_us,
        data: vec![1],
    }
}

#[test]
fn one_sharer_at_a_time_and_a_second_is_refused_by_name() {
    let s = ShareShared::default();
    let g1 = s.claim(&hello("Chrome Windows", Some(44_100))).unwrap();
    assert_eq!(g1, 1);
    let info = s.session().unwrap();
    assert_eq!(info.name, "Chrome Windows");
    assert_eq!(info.audio_rate, Some(44_100));
    assert_eq!(s.playout().rate(), 44_100);
    assert_eq!(s.claim(&hello("Mac", None)), Err("Chrome Windows".into()));
    let status = s.status();
    assert_eq!(status.refused, 1);
    assert_eq!(status.sessions, 1);
    s.release(g1 + 7);
    assert!(s.session().is_some(), "a stale release keeps the session");
    s.release(g1);
    assert!(s.session().is_none());
    let g2 = s.claim(&hello("Mac", None)).unwrap();
    assert_eq!(g2, 2);
    assert_eq!(s.playout().rate(), DEFAULT_RATE);
    assert_eq!(s.status().sessions, 2);
}

#[test]
fn a_stale_session_s_frames_are_dropped() {
    let s = ShareShared::default();
    let g = s.claim(&hello("a", Some(48_000))).unwrap();
    assert!(s.push_audio(g, 0, &[0.1; 4]));
    assert!(!s.push_audio(g + 1, 0, &[0.1; 4]));
    assert_eq!(s.playout().frames(), 2);
    assert!(s.push_video(g, key(5), 100));
    assert!(!s.push_video(g + 1, key(6), 100));
    assert_eq!(s.video().queued(), 1);
    s.release(g);
    assert!(!s.push_audio(g, 0, &[0.1; 4]));
    assert!(!s.push_video(g, key(7), 200));
    assert_eq!(s.video().queued(), 0, "a release drops the queued units");
}

#[test]
fn a_new_session_starts_empty() {
    let s = ShareShared::default();
    let g = s.claim(&hello("a", Some(48_000))).unwrap();
    s.push_audio(g, 0, &[0.1; 8]);
    s.push_video(g, key(0), 1_000);
    s.release(g);
    s.claim(&hello("b", Some(48_000))).unwrap();
    assert_eq!(s.playout().frames(), 0);
    assert_eq!(s.video().queued(), 0);
    assert_eq!(s.arrival_play_ts(5_000, 0), None);
}

#[test]
fn the_arrival_clock_and_the_fps_follow_the_pictures() {
    let s = ShareShared::default();
    let g = s.claim(&hello("a", None)).unwrap();
    for k in 0..40i64 {
        // 30 pictures a second, each arriving 80 ms after its capture.
        s.push_video(g, key(k * 33_333), k * 33_333 + 80_000);
    }
    assert_eq!(s.arrival_play_ts(2_000_000, 400_000), Some(1_520_000));
    // The arrivals less than 1 s before the newest: k = 9..=39.
    assert_eq!(s.status().fps_in, 31.0);
}

#[test]
fn the_status_reports_the_session_and_the_threads_figures() {
    let s = ShareShared::default();
    let idle = s.status();
    assert_eq!(idle.id, PROGRAM_SHARE_ID);
    assert_eq!(idle.label, PROGRAM_SHARE_LABEL);
    assert_eq!(idle.state, STATE_IDLE);
    assert!(!idle.connected && !idle.has_audio);
    assert_eq!((idle.sharer, idle.audio_rate, idle.fps_in), (None, 0, 0.0));
    s.set_input(InputFigures {
        state: STATE_BUFFERING,
        target_ms: 500.0,
        ppm: 12.5,
        rate_ppm: -3.0,
        locked: true,
        underruns: 2,
        skips: 6,
        shown: 5,
        boundaries: 99,
        resyncs: 1,
    });
    {
        let mut d = s.decode_figures();
        d.pictures = 7;
        d.decode_errors = 3;
        d.video_size = Some((1280, 720));
    }
    // Still idle while nobody shares, whatever the input says.
    assert_eq!(s.status().state, STATE_IDLE);
    let g = s.claim(&hello("NB", Some(48_000))).unwrap();
    s.push_audio(g, 0, &vec![0.0; 2 * 4_800]);
    let st = s.status();
    assert_eq!(st.state, STATE_BUFFERING);
    assert!(st.connected && st.has_audio);
    assert_eq!(st.sharer.as_deref(), Some("NB"));
    assert_eq!(st.audio_rate, 48_000);
    assert!((st.buffer_ms - 100.0).abs() < 1e-9);
    assert_eq!(
        (st.target_ms, st.ppm, st.rate_ppm, st.locked),
        (500.0, 12.5, -3.0, true)
    );
    assert_eq!((st.underruns, st.boundaries, st.resyncs), (2, 99, 1));
    assert_eq!((st.skips, st.overflow_frames), (6, 0));
    assert_eq!((st.pictures, st.decode_errors, st.shown), (7, 3, 5));
    assert_eq!(st.video_size.as_deref(), Some("1280x720"));
    s.release(g);
    s.claim(&hello("window", None)).unwrap();
    let st = s.status();
    assert_eq!(
        st.state, STATE_PLAYING,
        "a share with no sound plays at once"
    );
    assert_eq!((st.audio_rate, st.buffer_ms), (0, 0.0));
}

#[test]
fn a_wait_for_a_unit_returns_one_pushed_meanwhile_or_times_out() {
    let s = std::sync::Arc::new(ShareShared::default());
    let g = s.claim(&hello("a", None)).unwrap();
    assert!(s.wait_for_unit(Duration::from_millis(1)).is_none());
    let pusher = s.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        pusher.push_video(g, key(9), 0);
    });
    let mut got = None;
    for _ in 0..200 {
        got = s.wait_for_unit(Duration::from_millis(50));
        if got.is_some() {
            break;
        }
    }
    t.join().unwrap();
    assert_eq!(got.map(|(_, a)| a.ts_us), Some(9));
}

#[test]
fn stop_and_running_flags() {
    let s = ShareShared::default();
    assert!(!s.is_stopped() && !s.is_running());
    s.set_running(true);
    assert!(s.is_running());
    s.set_running(false);
    assert!(!s.is_running());
    s.stop();
    assert!(s.is_stopped());
}

#[test]
fn late_sound_after_played_silence_counts_as_one_underrun() {
    let s = ShareShared::default();
    let g = s.claim(&hello("a", Some(48_000))).unwrap();
    assert!(s.push_silence(g, 0, 1_000));
    assert!(!s.push_silence(g + 1, 0, 1_000));
    assert_eq!(s.playout().frames(), 1_000);
    assert!(s.take_back_silence(g, 400));
    assert_eq!(s.status().underruns, 0, "all of it was unplayed");
    assert_eq!(s.status().filled_frames, 600);
    s.playout().skip(500);
    assert!(!s.take_back_silence(g + 1, 300));
    assert!(s.take_back_silence(g, 300));
    assert_eq!(s.playout().frames(), 0);
    assert_eq!(s.status().underruns, 1, "200 frames stood inside the sound");
}

#[test]
fn a_new_rate_starts_a_fresh_buffer_the_same_rate_none() {
    let s = ShareShared::default();
    let g = s.claim(&hello("a", Some(48_000))).unwrap();
    s.push_audio(g, 0, &[0.1; 8]);
    assert!(s.set_audio_rate(g, 48_000));
    assert_eq!(s.playout().frames(), 4);
    assert!(!s.set_audio_rate(g + 1, 44_100));
    assert_eq!(s.playout().rate(), 48_000);
    assert!(s.set_audio_rate(g, 44_100));
    assert_eq!(s.playout().frames(), 0);
    assert_eq!(s.playout().rate(), 44_100);
    assert_eq!(s.status().audio_rate, 44_100);
    assert_eq!(s.session().unwrap().generation, g);
}

#[test]
fn the_status_counts_the_sound_the_fill_and_what_a_full_buffer_dropped() {
    let s = ShareShared::default();
    let g = s.claim(&hello("a", Some(8_000))).unwrap();
    s.push_audio(g, 0, &[0.1; 2 * 500]);
    s.push_silence(g, 0, 31_500);
    let st = s.status();
    assert_eq!((st.sound_frames, st.filled_frames), (500, 31_500));
    assert_eq!(st.overflow_frames, 0, "4 s at 8 kHz: exactly full");
    s.push_silence(g, 0, 7);
    s.push_audio(g, 0, &[0.1; 2 * 5]);
    let st = s.status();
    assert_eq!((st.sound_frames, st.filled_frames), (505, 31_507));
    assert_eq!(st.overflow_frames, 12);
    // Since the start, over sessions.
    s.release(g);
    s.claim(&hello("b", Some(8_000))).unwrap();
    assert_eq!(s.status().overflow_frames, 12);
}

#[test]
fn every_session_and_rate_has_a_buffer_of_its_own() {
    let s = ShareShared::default();
    let g = s.claim(&hello("a", Some(48_000))).unwrap();
    let first = s.session().unwrap().epoch;
    assert!(first > 0, "never the buffer from before any session");
    assert_eq!(s.playout().epoch(), first);
    s.set_audio_rate(g, 44_100);
    let second = s.session().unwrap().epoch;
    assert!(second > first);
    assert_eq!(s.playout().epoch(), second);
    s.release(g);
    s.claim(&hello("b", None)).unwrap();
    assert!(s.session().unwrap().epoch > second);
}

#[test]
fn share_sockets_are_bounded_and_a_closed_one_gives_its_place_free() {
    use super::MAX_SOCKETS;
    let s = std::sync::Arc::new(ShareShared::default());
    let mut seats: Vec<_> = (0..MAX_SOCKETS).map(|_| s.open_socket().unwrap()).collect();
    assert!(s.open_socket().is_none());
    assert!(s.open_socket().is_none(), "a refusal takes no place");
    seats.pop();
    let again = s.open_socket();
    assert!(again.is_some());
    assert!(s.open_socket().is_none());
}

/// #360 review: a key unit is needed from the first status on, per session.
#[test]
fn the_status_says_whether_this_session_needs_a_key_unit() {
    let shared = ShareShared::default();
    let g = shared.claim(&hello("a", None)).unwrap();
    let state = |s: &ShareShared| (s.status().needs_key, s.status().keys_done);
    assert_eq!(state(&shared), (true, 0));
    let au = AccessUnit {
        key: true,
        ts_us: 0,
        data: vec![1],
    };
    shared.push_video(g, au, 0);
    assert_eq!(state(&shared), (false, 0), "one is queued");
    shared.video().note_decoded(g, true, false);
    assert_eq!(state(&shared), (true, 1));
    shared.release(g);
    shared.claim(&hello("b", None)).unwrap();
    shared.video().note_decoded(g, true, true);
    assert_eq!(state(&shared), (true, 0), "the old one's key is not its");
}

#[test]
fn a_sharers_sound_break_is_counted_and_warned_of() {
    let shared = ShareShared::default();
    let g = shared.claim(&hello("a", Some(48_000))).unwrap();
    let text = logged(|| {
        assert!(shared.note_sound_break(g, 0));
        assert!(shared.note_sound_break(g, 250_000));
    });
    assert_eq!(text.matches(" WARN ").count(), 2, "{text}");
    assert!(text.contains("broke its sound off"), "{text}");
    assert_eq!(shared.status().sound_breaks, 2);
    shared.release(g);
    assert!(!shared.note_sound_break(g, 9_000_000), "a stale session's");
    assert_eq!(shared.status().sound_breaks, 2);
}

/// #360 review 3: the page broke the sound off at 1 s queued, under what a
/// grown buffer still plays. Its limit (`sp-ui/screen_share.js`) lies over the
/// deepest the buffer stands and under what it holds at all.
#[test]
fn the_pages_sound_limit_fits_the_buffer() {
    use super::audio_stage::{HARD_EXCESS_S, MAX_TARGET_S};
    let page = include_str!("../../../../sp-ui/screen_share.js");
    let held_ms: f64 = page
        .split_once("\nconst SOUND_HELD_MS = ")
        .and_then(|(_, rest)| rest.split_once(';'))
        .unwrap()
        .0
        .parse()
        .unwrap();
    let deepest_ms = (MAX_TARGET_S + HARD_EXCESS_S) * 1000.0;
    assert!(held_ms >= deepest_ms + 100.0, "{held_ms} ms");
    let full_ms = super::playout::PLAYOUT_MAX_S as f64 * 1000.0;
    assert!(held_ms <= full_ms - 100.0, "{held_ms} ms");
}

#[test]
fn only_a_full_buffer_that_drops_sound_warns() {
    let shared = ShareShared::default();
    let g = shared.claim(&hello("a", Some(48_000))).unwrap();
    let second = vec![0.0; 2 * 48_000];
    let text = logged(|| {
        for _ in 0..4 {
            shared.push_audio(g, 0, &second);
        }
    });
    assert_eq!((text.as_str(), shared.status().overflow_frames), ("", 0));
    let text = logged(|| {
        shared.push_audio(g, 0, &second[..20]);
    });
    assert!(text.contains("dropped its oldest sound"), "{text}");
    assert_eq!(shared.status().overflow_frames, 10);
}

/// The decoder waits while enough pictures are decoded ahead; the input
/// wakes it when it took one, not the next arrival or the wait's own end.
#[test]
fn a_taken_picture_wakes_the_waiting_decoder() {
    use super::video::{MAX_DECODED, Picture};
    let shared = std::sync::Arc::new(ShareShared::default());
    let g = shared.claim(&hello("a", None)).unwrap();
    let au = |ts_us| AccessUnit {
        key: true,
        ts_us,
        data: vec![1],
    };
    shared.push_video(g, au(99), 0);
    for ts_us in 0..MAX_DECODED as i64 {
        let picture = Picture {
            ts_us,
            width: 2,
            height: 2,
            nv12: crate::playback::frame_buf::SharedFrame::new(vec![0; 6]),
        };
        assert!(shared.video().push_picture(g, picture));
    }
    let s2 = shared.clone();
    let t = std::thread::spawn(move || {
        let from = std::time::Instant::now();
        let unit = s2.wait_for_unit(Duration::from_secs(20));
        (unit.map(|(_, au)| au.ts_us), from.elapsed())
    });
    std::thread::sleep(Duration::from_millis(300));
    assert!(!t.is_finished(), "enough is decoded ahead");
    assert!(shared.video().take_due(0).is_some());
    shared.wake_decoder();
    let (unit, waited) = t.join().unwrap();
    assert_eq!(unit, Some(99));
    assert!(waited < Duration::from_secs(10), "{waited:?}");
}

/// #360 review 4: a page sending `sound_break` texts in a loop gave one WARN
/// and one ledger loss each.
#[test]
fn sound_breaks_closer_than_250_ms_are_counted_apart_and_never_warned() {
    let shared = ShareShared::default();
    let g = shared.claim(&hello("a", Some(48_000))).unwrap();
    let at = [0, 1, 249_999, 250_000, 250_001, 600_000];
    let text = logged(|| {
        let counted: Vec<bool> = at.iter().map(|&t| shared.note_sound_break(g, t)).collect();
        assert_eq!(counted, [true, false, false, true, false, true]);
    });
    assert_eq!(text.matches(" WARN ").count(), 3, "{text}");
    let s = shared.status();
    assert_eq!((s.sound_breaks, s.sound_breaks_suppressed), (3, 3));
    // A new session starts its own spacing.
    shared.release(g);
    let g2 = shared.claim(&hello("b", Some(48_000))).unwrap();
    assert!(shared.note_sound_break(g2, 600_001));
}

#[test]
fn the_status_carries_the_airplay_receivers_last_status() {
    use sp_core::screen_share_airplay::AirplayStatus;
    let s = ShareShared::default();
    assert_eq!(s.status().airplay, None);
    let a = AirplayStatus {
        enabled: true,
        state: "running".into(),
        name: "Sála".into(),
        pin: Some("0719".into()),
        units: 3,
        ..AirplayStatus::default()
    };
    s.set_airplay(a.clone());
    assert_eq!(s.status().airplay, Some(a));
}

#[test]
fn a_gap_makes_this_sessions_queue_wait_for_a_key_unit_and_a_stale_one_says_nothing() {
    let shared = ShareShared::default();
    let g = shared.claim(&hello("a", None)).unwrap();
    shared.push_video(g, key(0), 0);
    assert!(!shared.video().needs_key());
    assert!(!shared.video_gap(g + 1), "not this session's");
    assert!(!shared.video().needs_key());
    assert!(shared.video_gap(g));
    assert!(shared.video().needs_key());
}

/// The race: a session's gap or unit passes its session check, then the
/// session is released and another claimed before it reaches the queue. The
/// queue the test swaps in under the held lock stands for that new session's.
fn after_a_reclaim(stale: impl FnOnce(&ShareShared, u64) -> bool + Send + 'static) {
    let shared = std::sync::Arc::new(ShareShared::default());
    let g = shared.claim(&hello("a", None)).unwrap();
    let mut queue = shared.video();
    let s = shared.clone();
    let t = std::thread::spawn(move || stale(&s, g));
    *queue = VideoQueue::new(g + 1);
    queue.push(key(0));
    drop(queue);
    assert!(!t.join().unwrap(), "the old session's call is refused");
    let queue = shared.video();
    assert!(!queue.needs_key(), "the new session's queue is untouched");
    assert_eq!(queue.received(), 1);
}

#[test]
fn a_stale_gap_after_a_reclaim_leaves_the_new_queue_untouched() {
    after_a_reclaim(|s, g| s.video_gap(g));
}

#[test]
fn a_stale_unit_after_a_reclaim_leaves_the_new_queue_untouched() {
    after_a_reclaim(|s, g| {
        let au = AccessUnit {
            key: false,
            ts_us: 0,
            data: vec![2],
        };
        s.push_video(g, au, 0)
    });
}

/// #364: what the Android phones' task made last stands in the status.
#[test]
fn the_android_phones_status_is_shown_as_set() {
    let shared = ShareShared::default();
    assert_eq!(shared.status().rtsp, None);
    let set = sp_core::screen_share_rtsp::RtspStatus {
        connections: 3,
        ..Default::default()
    };
    shared.set_rtsp(set.clone());
    assert_eq!(shared.status().rtsp, Some(set));
}
