//! #364: UxPlay's RTP streams through a real share (`ShareShared`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sp_core::screen_share::{AudioHello, Hello, VideoHello};

use super::*;
use crate::screen_share::phone::kind::{AIRPLAY, RTSP};

fn rtp(pt: u8, seq: u16, ts: u32, marker: bool, payload: &[u8]) -> Vec<u8> {
    rtp_of(7, pt, seq, ts, marker, payload)
}

fn rtp_of(ssrc: u32, pt: u8, seq: u16, ts: u32, marker: bool, payload: &[u8]) -> Vec<u8> {
    let mut d = vec![0x80, (u8::from(marker) << 7) | pt];
    d.extend_from_slice(&seq.to_be_bytes());
    d.extend_from_slice(&ts.to_be_bytes());
    d.extend_from_slice(&ssrc.to_be_bytes());
    d.extend_from_slice(payload);
    d
}

/// `frames` stereo frames of L16 big-endian, every sample `value`.
fn l16(frames: usize, value: i16) -> Vec<u8> {
    (0..frames * 2).flat_map(|_| value.to_be_bytes()).collect()
}

const IDR: &[u8] = &[0x65, 0x88, 0x84, 0x00];
const P_SLICE: &[u8] = &[0x41, 0x9a, 0x02];

fn feed() -> (Arc<ShareShared>, Feed) {
    let shared = Arc::new(ShareShared::default());
    (shared.clone(), Feed::new(shared, AIRPLAY))
}

#[test]
fn the_first_packet_claims_the_share_and_its_units_reach_the_queue() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 9000, true, IDR), 1_000_000);
    let s = shared.session().expect("a session");
    assert_eq!(s.name, AIRPLAY.name);
    assert_eq!(s.audio_rate, Some(AUDIO_RATE));
    assert_eq!(f.generation(), Some(s.generation));
    f.on_video(&rtp(96, 2, 12000, true, P_SLICE), 1_033_000);
    assert_eq!(shared.video().received(), 2);
    assert_eq!(f.counts.video_packets, 2);
    assert_eq!(f.counts.sessions, 1);
    assert_eq!(f.depay_counts().units, 2);
}

#[test]
fn a_notebook_sharing_refuses_the_phone_and_it_asks_again_after_2_s() {
    let (shared, mut f) = feed();
    let nb = Hello {
        kind: "hello".into(),
        name: "Chrome Windows".into(),
        video: VideoHello {
            codec: "avc1.42E028".into(),
            width: 1920,
            height: 1080,
        },
        audio: Some(AudioHello {
            rate: 48_000,
            channels: 2,
        }),
    };
    let g = shared.claim(&nb).unwrap();
    f.on_video(&rtp(96, 1, 0, true, IDR), 0);
    f.on_video(&rtp(96, 2, 3000, true, P_SLICE), 1_000_000);
    assert_eq!(f.counts.refused, 1, "asked once in its first 2 s");
    assert_eq!(f.generation(), None);
    shared.release(g);
    f.on_video(&rtp(96, 3, 6000, true, IDR), 1_500_000);
    assert_eq!(f.generation(), None, "not before 2 s");
    f.on_video(&rtp(96, 4, 9000, true, IDR), 2_000_000);
    assert!(f.generation().is_some());
    assert_eq!(shared.session().unwrap().name, AIRPLAY.name);
}

#[test]
fn three_seconds_without_a_packet_end_the_session() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 10_000_000);
    f.tick(12_999_999);
    assert!(shared.session().is_some());
    f.tick(13_000_000);
    assert!(shared.session().is_none());
    assert_eq!(f.generation(), None);
    f.on_video(&rtp(96, 2, 3000, true, IDR), 14_000_000);
    assert!(
        shared.session().is_some(),
        "a new packet starts a new session"
    );
    assert_eq!(f.counts.sessions, 2);
}

/// #364, the first real iPhone (26.12.2026): 5 s of pictures, 3 s of a still,
/// silent screen, and pictures again, with no key picture among them.
#[test]
fn a_mirroring_that_runs_keeps_its_session_through_a_still_silent_screen() {
    let (shared, mut f) = feed();
    let runs = Arc::new(AtomicBool::new(true));
    f.hold_while(runs.clone());
    f.on_video(&rtp(96, 1, 0, true, IDR), 10_000_000);
    let first = f.generation();
    f.tick(70_000_000);
    assert_eq!(f.generation(), first);
    f.on_video(&rtp(96, 2, 5_400_000, true, P_SLICE), 70_000_000);
    assert_eq!(f.generation(), first);
    assert_eq!(shared.video().dropped(), 0, "the picture goes on");
    assert_eq!(queued(&shared).len(), 2);
    // The phone ended it: then silence does end the session.
    runs.store(false, Ordering::Relaxed);
    f.tick(72_999_999);
    assert!(shared.session().is_some());
    f.tick(73_000_000);
    assert!(shared.session().is_none());
}

/// A still picture sends no packet for minutes, only signs of life.
#[test]
fn a_sign_of_life_counts_like_a_packet_for_the_idle_end() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 10_000_000);
    f.alive(12_000_000);
    f.tick(14_999_999);
    assert!(shared.session().is_some(), "3 s from the sign of life");
    f.tick(15_000_000);
    assert!(shared.session().is_none());
}

#[test]
fn a_session_begun_before_its_first_packet_holds_the_share_for_its_idle_time() {
    let (shared, mut f) = feed();
    assert!(f.begin(10_000_000));
    f.tick(12_999_999);
    assert_eq!(shared.session().map(|s| s.generation), f.generation());
    assert!(f.generation().is_some());
    let mut other = Feed::new(shared.clone(), RTSP);
    assert!(!other.begin(12_999_999), "the share is taken");
    f.tick(13_000_000);
    assert!(shared.session().is_none());
}

#[test]
fn a_session_stopped_from_outside_is_claimed_afresh() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 0);
    let g = f.generation().unwrap();
    shared.release(g);
    f.on_video(&rtp(96, 2, 3000, true, IDR), 33_000);
    assert!(f.generation().is_some_and(|n| n != g));
}

#[test]
fn sound_is_l16_big_endian_in_order() {
    let (shared, mut f) = feed();
    f.on_audio(&rtp(96, 1, 0, false, &l16(352, 16384)), 0);
    f.on_audio(&rtp(96, 2, 352, false, &l16(352, -16384)), 8_000);
    let mut p = shared.playout();
    assert_eq!(p.frames(), 704);
    let mut out = Vec::new();
    p.take(704, &mut out);
    assert_eq!(out[0], 0.5);
    assert_eq!(out[703], 0.5);
    assert_eq!(out[704], -0.5);
    assert_eq!(*out.last().unwrap(), -0.5);
    assert_eq!(f.counts.filled_frames, 0);
}

#[test]
fn a_lost_sound_packet_is_filled_with_silence_of_its_length() {
    let (shared, mut f) = feed();
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1000)), 0);
    // seq 2 (stamps 441..882) is lost
    f.on_audio(&rtp(96, 3, 882, false, &l16(441, 1000)), 20_000);
    assert_eq!(f.counts.filled_frames, 441);
    assert_eq!(shared.playout().frames(), 3 * 441);
}

#[test]
fn sound_at_or_behind_the_stamps_taken_is_dropped() {
    let (shared, mut f) = feed();
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1000)), 0);
    // 341 frames of this one overlap what was taken (over the jitter
    // `JITTER_FRAMES` keeps continuous)
    f.on_audio(&rtp(96, 2, 100, false, &l16(441, 1000)), 10_000);
    assert_eq!(f.counts.stale_frames, 341);
    assert_eq!(shared.playout().frames(), 441 + 100);
    // wholly behind
    f.on_audio(&rtp(96, 3, 0, false, &l16(441, 1000)), 20_000);
    assert_eq!(shared.playout().frames(), 441 + 100);
}

#[test]
fn a_jump_over_a_second_lays_the_clock_afresh_instead_of_filling() {
    let (shared, mut f) = feed();
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1000)), 0);
    f.on_audio(&rtp(96, 2, 5 * 44_100, false, &l16(441, 1000)), 10_000);
    assert_eq!(f.counts.relays, 1);
    assert_eq!(f.counts.filled_frames, 0);
    assert_eq!(shared.playout().frames(), 882);
}

#[test]
fn malformed_datagrams_are_counted_and_claim_nothing() {
    let (shared, mut f) = feed();
    f.on_video(&[0x80, 0x60], 0);
    f.on_audio(&rtp(96, 1, 0, false, &[1, 2, 3]), 0); // not whole frames
    assert_eq!(f.counts.bad_packets, 2);
    assert!(shared.session().is_none());
}

/// The access units queued for the decoder, oldest first.
fn queued(shared: &ShareShared) -> Vec<(bool, i64)> {
    let mut v = shared.video();
    let mut out = Vec::new();
    while let Some((_, au)) = v.next_to_decode() {
        out.push((au.key, au.ts_us));
    }
    out
}

#[test]
fn a_unit_is_stamped_at_its_own_timestamp() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, false, IDR), 0);
    // the unit of 0 is closed by the next timestamp's packet
    f.on_video(&rtp(96, 2, 3000, true, P_SLICE), 33_333);
    assert_eq!(queued(&shared), [(true, 0), (false, 33_333)]);
}

#[test]
fn a_far_jump_of_the_video_sequence_lays_its_clock_afresh() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 100, 0, true, IDR), 0);
    f.on_video(&rtp(96, 101, 3000, true, P_SLICE), 33_333);
    // the same SSRC, its numbers and its stamps started over
    f.on_video(&rtp(96, 30_000, 123_456_789, true, IDR), 1_000_000);
    let q = queued(&shared);
    assert_eq!(q.len(), 3);
    assert_eq!(q[2], (true, 1_000_000));
}

#[test]
fn after_a_broken_unit_the_queue_waits_for_a_key_unit() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 0);
    // seq 2 is lost: the unit of 3000 is broken, so is what refers to it
    f.on_video(&rtp(96, 3, 3000, true, P_SLICE), 33_333);
    f.on_video(&rtp(96, 4, 6000, true, P_SLICE), 66_667);
    assert!(shared.video().needs_key(), "a delta after the hole waits");
    f.on_video(&rtp(96, 5, 9000, true, IDR), 100_000);
    assert!(!shared.video().needs_key());
    assert_eq!(queued(&shared), [(true, 0), (true, 100_000)]);
}

#[test]
fn a_new_stream_that_starts_without_a_key_unit_waits_for_one() {
    let (shared, mut f) = feed();
    f.on_video(&rtp_of(7, 96, 1, 0, true, IDR), 0);
    f.on_video(&rtp_of(9, 96, 500, 77, true, P_SLICE), 33_333);
    f.on_video(&rtp_of(9, 96, 501, 3077, true, IDR), 66_666);
    let keys: Vec<bool> = queued(&shared).iter().map(|u| u.0).collect();
    assert_eq!(keys, [true, true]);
}

#[test]
fn a_refused_phone_asks_again_2_s_after_its_own_refusal() {
    let (shared, mut f) = feed();
    let g = shared
        .claim(&Hello {
            kind: "hello".into(),
            name: "Chrome Windows".into(),
            video: VideoHello {
                codec: "avc1.42E028".into(),
                width: 1920,
                height: 1080,
            },
            audio: None,
        })
        .unwrap();
    f.on_video(&rtp(96, 1, 0, true, IDR), 10_000_000);
    shared.release(g);
    f.on_video(&rtp(96, 2, 3000, true, IDR), 11_500_000);
    assert_eq!(f.generation(), None, "not before 2 s after the refusal");
    f.on_video(&rtp(96, 3, 6000, true, IDR), 12_000_000);
    assert!(f.generation().is_some());
}

#[test]
fn every_new_stream_is_counted_once() {
    let (_shared, mut f) = feed();
    f.on_video(&rtp_of(7, 96, 1, 0, true, IDR), 0);
    f.on_audio(&rtp_of(7, 96, 1, 0, false, &l16(441, 1)), 0);
    assert_eq!(f.counts.new_streams, 0);
    f.on_video(&rtp_of(9, 96, 1, 0, true, IDR), 10_000);
    f.on_video(&rtp_of(9, 96, 30_000, 0, true, IDR), 20_000);
    f.on_audio(&rtp_of(9, 96, 1, 0, false, &l16(441, 1)), 30_000);
    f.on_audio(&rtp_of(11, 96, 1, 0, false, &l16(441, 1)), 40_000);
    // a new SSRC is a new stream; the sequence's far jump only restarts the
    // depacketizer (its stamps ran on: no clock laid afresh)
    assert_eq!(f.counts.new_streams, 3);
    assert_eq!(f.counts.relays, 0);
    assert_eq!(f.depay_counts().restarts, 2);
    assert_eq!((f.counts.video_packets, f.counts.audio_packets), (3, 3));
}

#[test]
fn a_sound_datagram_that_is_no_rtp_is_counted_bad() {
    let (shared, mut f) = feed();
    f.on_audio(&[0x80, 0x60], 0);
    f.on_audio(&[0x80, 0x60, 0], 0);
    assert_eq!(f.counts.bad_packets, 2);
    assert_eq!(f.counts.audio_packets, 0);
    assert!(shared.session().is_none());
}

#[test]
fn a_sound_frame_is_two_channels_of_two_bytes() {
    let (shared, mut f) = feed();
    // six bytes: a frame and a half
    f.on_audio(&rtp(96, 1, 0, false, &[0, 1, 0, 2, 0, 3]), 0);
    assert_eq!(f.counts.bad_packets, 1);
    // eight bytes: two frames, each a left and a right sample
    f.on_audio(&rtp(96, 2, 0, false, &[0x40, 0, 0xc0, 0, 0x20, 0, 0, 0]), 0);
    let mut p = shared.playout();
    assert_eq!(p.frames(), 2);
    let mut out = Vec::new();
    p.take(2, &mut out);
    assert_eq!(out, [0.5, -0.5, 0.25, 0.0]);
}

#[test]
fn sound_partly_taken_already_is_stamped_from_its_first_new_frame() {
    let (shared, mut f) = feed();
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1000)), 0);
    // stamps 100.. arrive at 10 ms: 2267 µs; its first 341 frames were taken
    f.on_audio(&rtp(96, 2, 100, false, &l16(441, 1000)), 10_000);
    let p = shared.playout();
    assert_eq!(p.frames(), 441 + 100);
    // 2267 + 341 frames (7732 µs)
    assert_eq!(p.ts_at(441), Some(9_999));
}

#[test]
fn a_far_jump_of_the_sequence_with_running_stamps_keeps_the_video_clock() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 100, 0, true, IDR), 0);
    f.on_video(&rtp(96, 101, 3000, true, P_SLICE), 33_333);
    // packets lost past the reorder window: the sequence jumps, the stamps
    // run on (this one arrived 13 ms late)
    f.on_video(&rtp(96, 30_000, 6000, true, IDR), 80_000);
    assert_eq!(f.depay_counts().restarts, 1);
    let q = queued(&shared);
    assert_eq!(q[2], (true, 66_666), "stamped on the clock it had");
    assert_eq!(f.counts.relays, 0);
}

#[test]
fn the_depacketizers_counts_run_on_across_sessions() {
    let (_shared, mut f) = feed();
    f.on_video(&rtp_of(7, 96, 1, 0, true, IDR), 0);
    f.on_video(&rtp_of(9, 96, 1, 0, true, IDR), 10_000);
    f.tick(3_010_000);
    assert_eq!(f.generation(), None, "the first session ended");
    f.on_video(&rtp_of(9, 96, 2, 3000, true, IDR), 4_000_000);
    f.on_video(&rtp_of(11, 96, 1, 0, true, IDR), 4_010_000);
    assert_eq!(f.depay_counts().restarts, 2);
    assert_eq!(f.depay_counts().units, 4);
}

#[test]
fn a_stream_far_into_the_day_keeps_its_clock() {
    let (shared, mut f) = feed();
    for i in 0..4u16 {
        let at = 7_000_000 + i64::from(i) * 33_333;
        f.on_video(&rtp(96, i, u32::from(i) * 3000, true, IDR), at);
    }
    assert_eq!(f.counts.relays, 0);
    let q = queued(&shared);
    // 0.1 s after the first, within the 90 kHz mapping's rounding
    assert!(q[3].0 && (q[3].1 - 7_100_000).abs() <= 1, "{:?}", q[3]);
}

#[test]
fn a_new_session_takes_the_stream_afresh() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 100, 0, true, IDR), 0);
    f.tick(3_000_000);
    assert_eq!(f.generation(), None);
    // UxPlay again, its numbers just behind the last session's
    f.on_video(&rtp(96, 90, 0, true, IDR), 4_000_000);
    assert_eq!(f.depay_counts().stale, 0);
    assert_eq!(queued(&shared).len(), 1);
}

#[test]
fn after_a_re_lay_the_next_packet_is_judged_from_its_new_stamp() {
    let (_shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 0);
    // a forward jump: laid afresh on its arrival
    f.on_video(&rtp(96, 2, 900_000, true, IDR), 33_333);
    f.on_video(&rtp(96, 3, 903_000, true, IDR), 66_666);
    assert_eq!(f.counts.relays, 1, "the packet after a re-lay is on time");
}

#[test]
fn a_sound_hole_over_1_s_is_not_filled_and_moves_no_timeline() {
    let (shared, mut f) = feed();
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1)), 0);
    // 2.1 s later the stamps went on by 1.2 s: 0.9 s behind its arrival
    // (no timeline jump), but a hole too long to fill
    f.on_audio(&rtp(96, 2, 52_920, false, &l16(441, 1)), 2_100_000);
    f.on_audio(&rtp(96, 3, 53_361, false, &l16(441, 1)), 2_110_000);
    assert_eq!(f.counts.relays, 0);
    assert_eq!(f.counts.filled_frames, 0);
    let p = shared.playout();
    assert_eq!(p.frames(), 3 * 441);
    assert_eq!(p.ts_at(441), Some(1_200_000));
    assert_eq!(p.ts_at(882), Some(1_210_000));
}

/// The newest sound chunk's stamp.
fn last_sound_stamp(shared: &ShareShared) -> Option<i64> {
    let p = shared.playout();
    p.ts_at(p.produced() - 441)
}

#[test]
fn both_streams_pausing_together_stay_in_step() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 0);
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1)), 0);
    f.on_video(&rtp(96, 2, 3000, true, IDR), 33_333);
    f.on_audio(&rtp(96, 2, 1470, false, &l16(441, 1)), 33_333);
    // both pause: their stamps run on 1.2 s while 2.1 s pass
    f.on_video(&rtp(96, 3, 111_000, true, IDR), 2_133_333);
    f.on_audio(&rtp(96, 3, 54_390, false, &l16(441, 1)), 2_133_333);
    let picture = queued(&shared)[2].1;
    assert_eq!(
        (picture, last_sound_stamp(&shared)),
        (1_233_333, Some(1_233_333))
    );
    assert_eq!(f.counts.relays, 0);
}

#[test]
fn the_first_stamp_anchors_the_offset_at_its_arrival() {
    let mut t = SessionTimeline::new(UNITS_PER_S);
    assert_eq!(t.stamp(VIDEO_UNITS, 0, 5_000), (5_000, Laid::Anchored));
    // 1 s of the 90 kHz clock later, 0.3 s late: placed by the offset
    assert_eq!(
        t.stamp(VIDEO_UNITS, 90_000, 1_305_000),
        (1_005_000, Laid::Kept)
    );
    // the sound's clock is the same axis: 44 100 ticks after a sound
    // stamp of 0 is the same 1 s
    assert_eq!(
        t.stamp(AUDIO_UNITS, 44_100, 1_005_000),
        (1_005_000, Laid::Kept)
    );
}

#[test]
fn a_stamp_exactly_1_s_off_its_arrival_is_kept_and_one_more_re_lays() {
    for (ts, arrival, want) in [
        // ahead exactly 1 s / by 1 µs more
        (90_000, 0, (1_000_000, Laid::Kept)),
        (90_000, -1, (-1, Laid::Relaid)),
        // behind exactly 1 s / by 1 µs more
        (0, 1_000_000, (0, Laid::Kept)),
        (0, 1_000_001, (1_000_001, Laid::Relaid)),
    ] {
        let mut t = SessionTimeline::new(UNITS_PER_S);
        t.stamp(VIDEO_UNITS, 0, 0);
        assert_eq!(t.stamp(VIDEO_UNITS, ts, arrival), want, "{ts} at {arrival}");
    }
}

#[test]
fn a_re_lay_moves_the_offset_for_both_streams() {
    let mut t = SessionTimeline::new(UNITS_PER_S);
    t.stamp(VIDEO_UNITS, 0, 0);
    // the picture's stamps jumped 5 s on: laid afresh on its arrival
    assert_eq!(
        t.stamp(VIDEO_UNITS, 450_000, 40_000),
        (40_000, Laid::Relaid)
    );
    // the sound of the same jump stands on the moved offset at once
    assert_eq!(
        t.stamp(AUDIO_UNITS, 220_500 + 441, 50_000),
        (50_000, Laid::Kept)
    );
}

#[test]
fn a_stamp_unwraps_nearest_the_newest_one_across_either_clock_s_wrap() {
    let mut t = SessionTimeline::new(UNITS_PER_S);
    // the picture just before its 32-bit wrap, the sound far from its own
    t.stamp(VIDEO_UNITS, u32::MAX - 8_999, 0);
    // 0.2 s later the picture's clock has wrapped
    assert_eq!(t.stamp(VIDEO_UNITS, 9_000, 200_000), (200_000, Laid::Kept));
    // the sound one tick after that instant: (u32::MAX - 8_999 + 18_000) ×
    // 49 units mod 2^32, in 100-unit ticks, + 1 — the same 0.2 s on the one
    // axis, at or past the newest stamp so it is judged
    let units = (i64::from(u32::MAX) - 8_999 + 18_000) * VIDEO_UNITS;
    let sound = ((units % (1 << 32) + (1 << 32)) / AUDIO_UNITS + 1) as u32;
    let (stamp, laid) = t.stamp(AUDIO_UNITS, sound, 200_000);
    assert_eq!(laid, Laid::Kept);
    assert!((stamp - 200_000).abs() <= 23, "{stamp}");
}

/// Sound packets of `frames` frames from RTP time 0, arriving every packet's
/// length; `ts_of(k, natural)` gives packet `k`'s RTP time.
fn sound_run(
    f: &mut Feed,
    packets: u32,
    frames: u32,
    mut ts_of: impl FnMut(u32, u32) -> Option<u32>,
) {
    for k in 0..packets {
        let natural = k * frames;
        if let Some(ts) = ts_of(k, natural) {
            let at = i64::from(natural) * 1_000_000 / 44_100;
            f.on_audio(&rtp(96, k as u16, ts, false, &l16(frames as usize, 1)), at);
        }
    }
}

#[test]
fn a_one_tick_step_of_the_sound_s_stamps_is_neither_filled_nor_dropped() {
    // UxPlay re-anchors its sound clock at each sync packet (about every
    // second) and rtpL16pay truncates a split's time: the phone-NTP stamps
    // step ±1 tick against the frames, never a lost or repeated frame
    let (shared, mut f) = feed();
    sound_run(&mut f, 400, 441, |k, natural| {
        Some(match k / 100 {
            1 => natural + 1,
            2 => natural - 1,
            _ => natural,
        })
    });
    assert_eq!((f.counts.filled_frames, f.counts.stale_frames), (0, 0));
    assert_eq!(shared.playout().produced(), 400 * 441);
}

#[test]
fn a_lost_aac_eld_frame_still_reads_as_a_gap() {
    let (_shared, mut f) = feed();
    // 480-frame packets (one AAC-ELD frame each); the 50th never comes
    sound_run(&mut f, 100, 480, |k, natural| (k != 50).then_some(natural));
    assert_eq!(f.counts.filled_frames, 480);
}

#[test]
fn sound_stepped_back_0_3_s_is_dropped_until_it_is_new_again() {
    // UxPlay corrects its first sound estimate (DELAY_AAC) at the phone's
    // first sync packet: the stamps step back 0.3 s while the frames run on
    let (shared, mut f) = feed();
    let back = 13_230; // 0.3 s of 44.1 kHz ticks
    sound_run(&mut f, 400, 441, |k, natural| {
        Some(if k >= 100 { natural - back } else { natural })
    });
    // the overlap is dropped once, never queued on top of what was taken
    assert_eq!(f.counts.stale_frames, 13_230);
    assert_eq!(shared.playout().produced(), 400 * 441 - 13_230);
}

#[test]
fn a_sound_hole_or_overlap_of_239_frames_runs_on_and_240_is_filled_or_dropped() {
    // (RTP time of the second 441-frame packet, filled, dropped, its first
    // frame's stamp): 441 ticks continue the first packet exactly; a hole is
    // counted from the µs stamps, so 241 ticks read 240 frames
    for (ts, filled, dropped, first_at) in [
        (441 + 239, 0, 0, 10_000),
        (441 + 241, 240, 0, 15_464),
        (441 - 239, 0, 0, 10_000),
        (441 - 240, 0, 240, 9_999),
    ] {
        let (shared, mut f) = feed();
        f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1)), 0);
        f.on_audio(&rtp(96, 2, ts, false, &l16(441, 1)), 10_000);
        assert_eq!(
            (f.counts.filled_frames, f.counts.stale_frames),
            (filled, dropped),
            "{ts}"
        );
        let p = shared.playout();
        assert_eq!(p.ts_at(441 + filled), Some(first_at), "{ts}");
    }
}

#[test]
fn an_older_stamp_is_late_data_until_nothing_reached_the_newest_for_over_1_s() {
    // the picture reached 1 s; an older one 1.5 s behind its arrival is late
    // data while the newest is at most 1 s old, then judged (and re-laid)
    for (arrival, want) in [
        (2_000_000, (500_000, Laid::Late)),
        (2_000_001, (2_000_001, Laid::Relaid)),
    ] {
        let mut t = SessionTimeline::new(UNITS_PER_S);
        t.stamp(VIDEO_UNITS, 0, 0);
        t.stamp(VIDEO_UNITS, 90_000, 1_000_000);
        assert_eq!(t.stamp(VIDEO_UNITS, 45_000, arrival), want, "{arrival}");
    }
    // a late packet leaves the newest as it was: the next one on time is
    // judged against it
    let mut t = SessionTimeline::new(UNITS_PER_S);
    t.stamp(VIDEO_UNITS, 0, 0);
    t.stamp(VIDEO_UNITS, 90_000, 1_000_000);
    t.stamp(VIDEO_UNITS, 0, 1_500_000);
    assert_eq!(
        t.stamp(VIDEO_UNITS, 135_000, 1_500_000),
        (1_500_000, Laid::Kept)
    );
}

#[test]
fn after_a_sound_jump_over_1_s_the_sound_runs_on_from_its_new_stamp() {
    let (_shared, mut f) = feed();
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1)), 0);
    // 2.1 s later the stamps went on 1.2 s (0.9 s behind: no re-lay): a
    // hole over 1 s, neither filled nor dropped, the next stamp laid after it
    f.on_audio(&rtp(96, 2, 52_920, false, &l16(441, 1)), 2_100_000);
    // the packet after it is lost: its 441 frames are filled
    f.on_audio(&rtp(96, 4, 53_802, false, &l16(441, 1)), 2_120_000);
    assert_eq!(f.counts.relays, 0);
    assert_eq!((f.counts.filled_frames, f.counts.stale_frames), (441, 0));
}

#[test]
fn a_20_ppm_phone_audio_clock_against_ntp_neither_fills_nor_drops() {
    // the phone's sound clock counts frames, UxPlay stamps them by NTP: at
    // ±20 ppm the stamps run 12 ms off the frames over 600 s, never a loss
    for ppm in [20, -20] {
        let (_shared, mut f) = feed();
        sound_run(&mut f, 60_000, 441, |_, natural| {
            Some((i64::from(natural) + i64::from(natural) * ppm / 1_000_000) as u32)
        });
        assert_eq!(
            (f.counts.filled_frames, f.counts.stale_frames),
            (0, 0),
            "{ppm} ppm"
        );
    }
}

#[test]
fn an_overlap_drop_fades_across_the_splice() {
    let (shared, mut f) = feed();
    // 100 ms at +0.5, then 100 ms at -0.5 stamped 300 frames back: the
    // overlap is dropped and the two meet at a splice
    f.on_audio(&rtp(96, 1, 0, false, &l16(4_410, 16_384)), 0);
    f.on_audio(&rtp(96, 2, 4_110, false, &l16(4_410, -16_384)), 100_000);
    assert_eq!(f.counts.stale_frames, 300);
    let mut p = shared.playout();
    let n = p.frames();
    assert_eq!(n, 4_410 + 4_110);
    let mut out = Vec::new();
    p.take(n, &mut out);
    let left: Vec<f32> = out.as_chunks::<2>().0.iter().map(|f| f[0]).collect();
    let step = left
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);
    assert!(step <= 0.01, "a step of {step} at the splice");
    // faded only around the splice: full level on both sides of it
    assert_eq!((left[0], left[n - 1]), (0.5, -0.5));
}

/// Every sample the playout holds, left channel.
fn playout_left(shared: &ShareShared) -> Vec<f32> {
    let mut p = shared.playout();
    let n = p.frames();
    let mut out = Vec::new();
    p.take(n, &mut out);
    out.as_chunks::<2>().0.iter().map(|f| f[0]).collect()
}

/// The largest step between two neighbouring samples.
fn largest_step(left: &[f32]) -> f32 {
    left.windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max)
}

#[test]
fn every_discontinuity_of_the_sound_fades_across_its_join() {
    let mut hard = Vec::new();
    // (case, second packet: ssrc, RTP time, arrival) after 100 ms at +0.5;
    // the second is 100 ms at -0.5
    for (case, ssrc, ts, at) in [
        // a lost 133-frame piece: under JITTER_FRAMES, spliced
        ("lost piece", 7, 4_410 + 133, 100_000),
        // the stamps went on 1.2 s while 2.1 s passed: no re-lay, no fill
        ("jump over 1 s", 7, 4_410 + 52_920, 2_100_000),
        // the stamps jumped 5 s: the offset is re-laid
        ("re-lay", 7, 4_410 + 220_500, 100_000),
        // UxPlay's pipeline started again
        ("new SSRC", 9, 4_410, 100_000),
    ] {
        let (shared, mut f) = feed();
        f.on_audio(&rtp_of(7, 96, 1, 0, false, &l16(4_410, 16_384)), 0);
        f.on_audio(&rtp_of(ssrc, 96, 2, ts, false, &l16(4_410, -16_384)), at);
        let left = playout_left(&shared);
        assert_eq!(left.len(), 8_820, "{case}");
        assert_eq!((left[0], left[8_819]), (0.5, -0.5), "{case}");
        let step = largest_step(&left);
        if step > 0.01 {
            hard.push(format!("{case}: a step of {step}"));
        }
    }
    assert!(hard.is_empty(), "hard joins: {hard:?}");
}

#[test]
fn a_one_tick_step_of_the_stamps_never_fades_the_sound() {
    // jitter is no join: the level never dips (a fade would)
    let (shared, mut f) = feed();
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 16_384)), 0);
    f.on_audio(&rtp(96, 2, 442, false, &l16(441, 16_384)), 10_000);
    f.on_audio(&rtp(96, 3, 882, false, &l16(441, 16_384)), 20_000);
    let left = playout_left(&shared);
    assert!(left.iter().all(|&x| x == 0.5), "a dip at a one-tick step");
}

#[test]
fn a_hole_of_8_frames_inside_the_jitter_range_is_a_splice_and_7_is_not() {
    // the hole is counted from the µs stamps: 9 ticks read 8 frames, 8 read 7
    for (ticks, dips) in [(8, false), (9, true)] {
        let (shared, mut f) = feed();
        f.on_audio(&rtp(96, 1, 0, false, &l16(441, 16_384)), 0);
        f.on_audio(&rtp(96, 2, 441 + ticks, false, &l16(441, 16_384)), 10_000);
        let left = playout_left(&shared);
        let lowest = left.iter().copied().fold(1.0f32, f32::min);
        assert_eq!(lowest < 0.5, dips, "{ticks} ticks: lowest {lowest}");
    }
}

#[test]
fn a_video_packet_of_the_same_ssrc_is_no_new_stream() {
    // CI run 49840767869 shard 216: with `!=` -> `==`
    // `every_new_stream_is_counted_once` still summed to 3 (one same-SSRC
    // picture counted, the new one not); here only the picture stream moves.
    let (_shared, mut f) = feed();
    f.on_video(&rtp_of(7, 96, 1, 0, true, IDR), 0);
    f.on_video(&rtp_of(7, 96, 2, 3_000, true, IDR), 33_000);
    f.on_video(&rtp_of(7, 96, 3, 6_000, true, IDR), 66_000);
    assert_eq!(f.counts.new_streams, 0);
    f.on_video(&rtp_of(9, 96, 4, 9_000, true, IDR), 99_000);
    assert_eq!(f.counts.new_streams, 1);
}

/// The measure of the two streams does not depend on where the timeline lies.
#[test]
fn ahead_is_the_stamp_less_its_arrival_without_the_offset() {
    let mut t = SessionTimeline::new(UNITS_PER_S);
    t.offset = 5_000;
    assert_eq!(t.ahead(1_035_000, 1_000_000), 30_000);
}

/// Only a phone whose streams have clocks of their own gets a stream laid
/// on its arrival, by its first packet alone; AirPlay's one clock is never
/// moved apart.
#[test]
fn a_streams_own_offset_is_taken_once_and_never_for_airplay() {
    let far = 40 * 90_000;
    let picture = |ts: u32| {
        let mut d = vec![0x80, 0x80 | 96, 0, 1];
        d.extend_from_slice(&ts.to_be_bytes());
        d.extend_from_slice(&[0, 0, 0, 7, 0x65, 0x88, 0x84]);
        d
    };
    for (kind, own) in [(RTSP, true), (AIRPLAY, false)] {
        // the sound first, the picture 40 s off it
        let mut f = Feed::new(Arc::new(ShareShared::default()), kind);
        f.on_pcm(9, 0, &[0.0; 882], 50_000_000);
        f.on_video(&picture(far), 50_000_000);
        assert_eq!(f.video_shift != 0, own, "{}", kind.tag);
        let first = f.video_shift;
        f.on_video(&picture(far + 9_000), 50_300_000);
        assert_eq!(f.video_shift, first, "a late packet lays nothing again");
        // the picture first, the sound 40 s off it
        let mut f = Feed::new(Arc::new(ShareShared::default()), kind);
        f.on_video(&picture(0), 50_000_000);
        f.on_pcm(9, 40 * kind.audio_rate, &[0.0; 882], 50_000_000);
        assert_eq!(f.audio_shift != 0, own, "{}", kind.tag);
    }
}
