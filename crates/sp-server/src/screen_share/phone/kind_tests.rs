use super::*;
use std::sync::Arc;

use crate::screen_share::ShareShared;
use crate::screen_share::phone::feed::{Feed, Laid, OWN_OFFSET_US, SessionTimeline};

#[test]
fn every_kinds_clock_is_whole_ticks_of_both_rates() {
    for k in [AIRPLAY, RTSP] {
        assert_eq!(k.video_units() * VIDEO_CLOCK, k.units_per_s, "{}", k.tag);
        assert_eq!(
            k.audio_units() * i64::from(k.audio_rate),
            k.units_per_s,
            "{}",
            k.tag
        );
    }
    assert_eq!((RTSP.video_units(), RTSP.audio_units()), (8, 15));
    assert_eq!((AIRPLAY.video_units(), AIRPLAY.audio_units()), (49, 100));
}

const S: i64 = 1_000_000;

/// ScreenStream stamps both streams by one clock with no offset: the second
/// stream keeps its own times, so their distance is the phone's.
#[test]
fn a_stream_that_fits_the_others_clock_is_not_moved() {
    let mut t = SessionTimeline::new(RTSP.units_per_s);
    t.stamp(8, 900_000, 100 * S); // 10 s of the phone's clock
    assert_eq!(t.shift_for(15, 480_000, 100 * S + 300_000), 0);
    let (at, laid) = t.stamp(15, 480_000, 100 * S + 300_000);
    assert_eq!((at, laid), (100 * S, Laid::Kept));
}

/// ffmpeg gives each stream a random offset: the second is laid on its
/// arrival, and no re-lay moves the first.
#[test]
fn a_stream_with_an_offset_of_its_own_is_laid_on_its_arrival() {
    for first in [480_000u32, 3_000_000_000, u32::MAX - 5] {
        let mut t = SessionTimeline::new(RTSP.units_per_s);
        t.stamp(8, 900_000_000, 100 * S);
        let shift = t.shift_for(15, first, 100 * S + 40_000);
        for (ticks, us) in [(0u32, 0i64), (960, 20_000), (1_920, 40_000)] {
            let ts = first.wrapping_add(ticks).wrapping_add(shift);
            let (at, laid) = t.stamp(15, ts, 100 * S + 40_000 + us);
            assert!((at - (100 * S + 40_000 + us)).abs() <= 21, "{first}: {at}");
            assert_eq!(laid, Laid::Kept);
        }
        let (at, laid) = t.stamp(8, 900_009_000, 100 * S + 100_000);
        assert_eq!((at, laid), (100 * S + 100_000, Laid::Kept));
    }
}

/// One clock, but the sound's first packet stood in the Wi-Fi: it keeps its
/// own time beside the picture.
#[test]
fn a_late_first_packet_is_no_offset_of_its_own() {
    let mut t = SessionTimeline::new(RTSP.units_per_s);
    t.stamp(8, 900_000, 100 * S);
    let late = OWN_OFFSET_US;
    assert_eq!(t.shift_for(15, 480_000, 100 * S + late), 0);
    assert_ne!(t.shift_for(15, 480_000, 100 * S + late + 1), 0);
}

/// The app threw sound away and stamped on as if nothing were missing: the
/// feed finds it and fills the hole, so picture and sound stay together.
#[test]
fn sound_the_phone_lost_silently_is_filled() {
    let shared = Arc::new(ShareShared::default());
    let mut f = Feed::new(shared, RTSP);
    let mut seq = 0u16;
    let mut sent = 0u32;
    let pcm = [0.1f32; 1_920];
    for i in 0..1_000u32 {
        let now = 50 * S + i64::from(i) * 20_000;
        seq += 1;
        let mut d = vec![0x80, 0x80 | 96];
        d.extend_from_slice(&seq.to_be_bytes());
        d.extend_from_slice(&(i * 1_800).to_be_bytes());
        d.extend_from_slice(&7u32.to_be_bytes());
        d.extend_from_slice(&[0x65, 0x88, 0x84]);
        f.on_video(&d, now);
        if (400..425).contains(&i) {
            continue; // half a second is thrown away
        }
        f.on_pcm(9, sent * 960, &pcm, now);
        sent += 1;
    }
    let c = f.counts;
    assert_eq!((c.sound_moves, c.relays), (1, 0));
    assert_eq!((c.filled_frames, c.stale_frames), (24_000, 0));
}

#[test]
fn the_first_stream_needs_no_shift() {
    let t = SessionTimeline::new(RTSP.units_per_s);
    assert_eq!(t.shift_for(8, 123_456, 77 * S), 0);
}
