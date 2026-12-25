//! #364: what a cast writes about itself, by hand-made numbers and through
//! the real feed.

use std::sync::Arc;

use super::super::feed::{AUDIO_RATE, Feed, follows};
use super::*;
use crate::screen_share::ShareShared;
use crate::screen_share::phone::kind::AIRPLAY;
use crate::test_log::{Captured, capturing};

const S: i64 = 1_000_000;

#[test]
fn a_stream_keeps_its_least_mean_and_most_and_its_longest_silence() {
    let mut t = CastTally::start("airplay", 0, Losses::default());
    assert_eq!(t.cast.video.mean_us(), None);
    assert_eq!(t.cast.lead_us(), None);
    for (ahead, at) in [(-30, 100), (-10, 200), (-50, 900), (-50, 950)] {
        t.video(at + ahead, at);
    }
    t.audio(1_000 - 95, 1_000);
    let v = t.cast.video;
    assert_eq!((v.packets, v.least_us, v.most_us), (4, -50, -10));
    assert_eq!(v.mean_us(), Some(-35));
    assert_eq!(v.quiet_us, 700);
    assert_eq!(v.quiet_us_at(1_000), 700);
    assert_eq!(v.quiet_us_at(1_700), 750, "a silence that still runs");
    assert_eq!(t.cast.lead_us(), Some(60), "the sound arrives 60 µs later");
}

#[test]
fn the_sounds_clock_is_read_over_ten_unbroken_seconds() {
    let mut t = CastTally::default();
    t.sound(3, 44_100, 44_100, false);
    // one second of frames each time, the stamps 100 µs short of a second
    for i in 0..10 {
        t.sound(7 + i * (S - 100), 44_100, 44_100, true);
    }
    assert_eq!(t.sound_ppm(), None, "9 s");
    t.sound(7 + 10 * S, 44_100, 44_100, true);
    assert_eq!(t.sound_ppm(), Some(0), "10 s of frames in 10 s of stamps");
    t.sound(7 + 11 * S - 1_100, 44_100, 44_100, true);
    assert_eq!(t.sound_ppm(), Some(100));
    // a hole or a late packet ends the run; the longest one stays the reading
    t.sound(2 * S, 44_100, 44_100, false);
    for i in 0..11 {
        t.sound(20 * S + i * (S - 200), 44_100, 44_100, true);
    }
    assert_eq!(t.sound_ppm(), Some(100), "11 s of the first run");
    t.sound(31 * S - 2_400, 44_100, 44_100, true);
    t.sound(32 * S - 2_400, 44_100, 44_100, true);
    assert_eq!(t.sound_ppm(), Some(200), "the second run is longer now");
}

fn rtp(seq: u16, ts: u32, payload: &[u8]) -> Vec<u8> {
    let mut d = vec![0x80, 0x80 | 96];
    d.extend_from_slice(&seq.to_be_bytes());
    d.extend_from_slice(&ts.to_be_bytes());
    d.extend_from_slice(&7u32.to_be_bytes());
    d.extend_from_slice(payload);
    d
}

/// 61 s of a cast: 10 pictures and 10 sounds a second, the picture 20 ms
/// late against its stamps and the sound another 50 ms, 4410 frames each.
fn cast(f: &mut Feed) {
    let sound = vec![0u8; 4410 * 4];
    for i in 0..610u32 {
        let at = i64::from(i) * 100_000;
        let late = if i == 0 { 0 } else { 20_000 };
        f.on_video(&rtp(i as u16, i * 9_000, &[0x65, 0x88, 0x84]), at + late);
        f.on_audio(&rtp(i as u16, i * 4_410, &sound), at + 70_000);
        f.tick(at + 70_000);
    }
}

#[test]
fn a_cast_writes_a_line_a_minute_and_one_at_its_end() {
    let cap = Captured::default();
    let shared = Arc::new(ShareShared::default());
    let mut f = Feed::new(shared.clone(), AIRPLAY);
    tracing::subscriber::with_default(capturing(&cap), || {
        cast(&mut f);
        f.tick(60_970_000 + 2_999_999);
        assert!(cap.lines_with("the whole cast").is_empty());
        f.tick(60_970_000 + 3 * S);
    });
    assert_eq!(AUDIO_RATE, 44_100);
    let minutes = cap.lines_with("measured, a minute of the cast");
    assert_eq!(minutes.len(), 1, "{}", cap.text());
    for part in [
        "seconds=60",
        "video_packets=601",
        "lead_ms=Some(50.0",
        "sound_ppm=Some(0)",
        "filled_frames=0",
    ] {
        assert!(minutes[0].contains(part), "{part}: {}", minutes[0]);
    }
    let whole = cap.lines_with("airplay: measured, the whole cast");
    assert_eq!(whole.len(), 1, "{}", cap.text());
    for part in [
        "seconds=63",
        "video_packets=610",
        "audio_packets=610",
        "audio_ahead_ms=Some([-70.0, -70.0, -70.0])",
        "video_quiet_ms=3050.0",
        "audio_quiet_ms=3000.0",
        "video_lost_packets=0",
        "relays=0",
    ] {
        assert!(whole[0].contains(part), "{part}: {}", whole[0]);
    }
}

#[test]
fn a_line_names_only_what_its_own_cast_lost() {
    let cap = Captured::default();
    let mut f = Feed::new(Arc::new(ShareShared::default()), AIRPLAY);
    let sound = vec![0u8; 441 * 4];
    let unit = [0x65, 0x88, 0x84];
    tracing::subscriber::with_default(capturing(&cap), || {
        // two casts; in each a packet of pictures and 882 frames are lost,
        // and 441 frames come twice
        for from in [0i64, 10 * S] {
            for (seq, ts) in [(1u16, 0u32), (2, 441), (5, 1_764), (6, 1_764)] {
                let at = from + i64::from(ts) * S / 44_100;
                f.on_audio(&rtp(seq, ts, &sound), at);
                if seq != 2 && seq != 6 {
                    f.on_video(&rtp(seq / 2, ts * 90 / 44, &unit), at);
                }
            }
            f.tick(from + 5 * S);
        }
    });
    let whole = cap.lines_with("measured, the whole cast");
    assert_eq!(whole.len(), 2, "{}", cap.text());
    for line in &whole {
        for part in [
            "filled_frames=882",
            "stale_frames=441",
            "video_lost_packets=1",
        ] {
            assert!(line.contains(part), "{part}: {line}");
        }
    }
}

#[test]
fn a_line_comes_at_the_full_minute_and_the_next_one_counts_from_there() {
    let cap = Captured::default();
    let mut t = CastTally::start("airplay", 5 * S, Losses::default());
    tracing::subscriber::with_default(capturing(&cap), || {
        t.video(5 * S, 5 * S);
        t.tick(65 * S - 1, Losses::default());
        assert!(cap.lines_with("a minute").is_empty());
        t.tick(65 * S, Losses::default());
        assert_eq!(cap.lines_with("a minute").len(), 1);
        t.tick(125 * S - 1, Losses::default());
        assert_eq!(cap.lines_with("a minute").len(), 1);
        t.tick(125 * S, Losses::default());
    });
    let lines = cap.lines_with("a minute");
    assert_eq!(lines.len(), 2);
    // no picture in the second minute: none counted, the silence runs on
    for part in ["seconds=60", "video_packets=0", "video_quiet_ms=120000.0"] {
        assert!(lines[1].contains(part), "{part}: {}", lines[1]);
    }
    assert_eq!(t.cast.video.packets, 1, "the whole cast keeps counting");
}

#[test]
fn sound_follows_within_the_stamps_jitter() {
    // 8 frames = 181.4 µs
    assert!(follows(1_000_181, 1_000_000, AUDIO_RATE) && follows(999_819, 1_000_000, AUDIO_RATE));
    assert!(!follows(1_000_182, 1_000_000, AUDIO_RATE) && !follows(999_818, 1_000_000, AUDIO_RATE));
}

#[test]
fn a_stream_that_sends_nothing_reads_as_silent_from_the_start() {
    let mut t = CastTally::start("airplay", 10 * S, Losses::default());
    assert_eq!(t.cast.audio.quiet_us_at(14 * S), 4 * S);
    t.audio(15 * S, 15 * S);
    assert_eq!(t.cast.audio.quiet_us, 5 * S);
}

#[test]
fn a_hole_ends_the_sounds_run_in_the_feed() {
    let cap = Captured::default();
    let mut f = Feed::new(Arc::new(ShareShared::default()), AIRPLAY);
    let sound = vec![0u8; 4_410 * 4];
    tracing::subscriber::with_default(capturing(&cap), || {
        // 20 s of sound, 100 ms of it missing after 12 s
        for i in (0..200u32).filter(|i| *i != 120) {
            f.on_audio(&rtp(i as u16, i * 4_410, &sound), i64::from(i) * 100_000);
        }
        f.tick(30 * S);
    });
    let whole = cap.lines_with("the whole cast");
    assert_eq!(whole.len(), 1, "{}", cap.text());
    // the run is packets 1 to 119: the first packet follows nothing
    for part in ["sound_ppm=Some(0)", "sound_run_s=11", "filled_frames=4410"] {
        assert!(whole[0].contains(part), "{part}: {}", whole[0]);
    }
}

#[test]
fn a_re_laid_stamp_starts_the_counting_afresh() {
    let cap = Captured::default();
    let mut f = Feed::new(Arc::new(ShareShared::default()), AIRPLAY);
    let unit = [0x65, 0x88, 0x84];
    tracing::subscriber::with_default(capturing(&cap), || {
        // a picture a second, each 0.4 s later against its stamp than the
        // one before: the fourth is over 1 s off and re-lays the offset
        for i in 0..6u32 {
            f.on_video(&rtp(i as u16, i * 90_000, &unit), i64::from(i) * 1_400_000);
        }
        f.tick(5 * 1_400_000 + 3 * S);
    });
    let before = cap.lines_with("up to a re-laid stamp");
    assert_eq!(before.len(), 1, "{}", cap.text());
    assert!(before[0].contains("video_ahead_ms=Some([-800.0, -400.0, 0.0])"));
    let whole = cap.lines_with("the whole cast");
    assert!(
        whole[0].contains("video_ahead_ms=Some([-800.0, -400.0, 0.0])")
            && whole[0].contains("video_packets=3")
            && whole[0].contains("relays=1"),
        "{}",
        whole[0]
    );
}
