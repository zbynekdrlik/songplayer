//! #364: UxPlay's RTP streams through a real share (`ShareShared`).

use std::sync::Arc;

use sp_core::screen_share::{AudioHello, Hello, VideoHello};

use super::*;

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
    (shared.clone(), Feed::new(shared))
}

#[test]
fn the_first_packet_claims_the_share_and_its_units_reach_the_queue() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 9000, true, IDR), 1_000_000);
    let s = shared.session().expect("a session");
    assert_eq!(s.name, SHARER_NAME);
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
    assert_eq!(shared.session().unwrap().name, SHARER_NAME);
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
    // half of this one overlaps what was taken
    f.on_audio(&rtp(96, 2, 220, false, &l16(441, 1000)), 10_000);
    assert_eq!(f.counts.stale_frames, 221);
    assert_eq!(shared.playout().frames(), 441 + 220);
    // wholly behind
    f.on_audio(&rtp(96, 3, 0, false, &l16(441, 1000)), 20_000);
    assert_eq!(shared.playout().frames(), 441 + 220);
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
fn a_new_video_stream_in_the_session_is_stamped_on_its_own_clock() {
    let (shared, mut f) = feed();
    f.on_video(&rtp_of(7, 96, 50_000, 0, true, IDR), 0);
    f.on_video(&rtp_of(7, 96, 50_001, 3000, true, P_SLICE), 33_333);
    // the phone mirrors again within the 3 s: a new SSRC, new numbers
    f.on_video(&rtp_of(9, 96, 12, 123_456_789, true, IDR), 1_000_000);
    let q = queued(&shared);
    assert_eq!(q.len(), 3);
    assert_eq!(q[2], (true, 1_000_000));
}

#[test]
fn a_new_audio_stream_in_the_session_lays_its_clock_afresh() {
    let (shared, mut f) = feed();
    f.on_audio(&rtp_of(7, 96, 1, 0, false, &l16(441, 1000)), 0);
    f.on_audio(&rtp_of(9, 96, 900, 999_999, false, &l16(441, 1000)), 20_000);
    assert_eq!(f.counts.relays, 0, "a new stream is no jump");
    assert_eq!(f.counts.filled_frames, 0);
    assert_eq!(shared.playout().frames(), 882);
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
    // stamps 220.. arrive at 10 ms: 4988 µs; its first 221 frames were taken
    f.on_audio(&rtp(96, 2, 220, false, &l16(441, 1000)), 10_000);
    let p = shared.playout();
    assert_eq!(p.frames(), 441 + 220);
    // 4988 + 221 frames (5011 µs)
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
fn the_pictures_clock_is_laid_afresh_only_past_half_a_second_ahead_of_its_arrival() {
    // after the settling window, a stamp exactly 0.5 s (the settling step)
    // ahead of its arrival is kept
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 0);
    f.on_video(&rtp(96, 2, 234_000, true, IDR), 2_100_000);
    assert_eq!(f.counts.relays, 0);
    assert_eq!(queued(&shared)[1], (true, 2_600_000));
    // one tick more is a jump: laid afresh on its arrival
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 0);
    f.on_video(&rtp(96, 2, 234_001, true, IDR), 2_100_000);
    assert_eq!(f.counts.relays, 1);
    assert_eq!(queued(&shared)[1], (true, 2_100_000));
    // a second jump counts on
    f.on_video(&rtp(96, 3, 900_001, true, IDR), 2_100_000);
    assert_eq!(f.counts.relays, 2);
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
    assert_eq!(q[3], (true, 7_099_999));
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
fn a_wifi_stall_burst_is_late_never_a_jump() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 0);
    f.on_video(&rtp(96, 2, 3000, true, IDR), 33_333);
    // a 1.5 s stall: two pictures 0.7 s apart arrive together
    f.on_video(&rtp(96, 3, 6000, true, IDR), 1_566_666);
    f.on_video(&rtp(96, 4, 69_000, true, IDR), 1_566_700);
    // then the stream as before
    f.on_video(&rtp(96, 5, 144_000, true, IDR), 1_600_000);
    f.on_video(&rtp(96, 6, 147_000, true, IDR), 1_633_333);
    assert_eq!(f.counts.relays, 0);
    let stamps: Vec<i64> = queued(&shared).iter().map(|u| u.1).collect();
    // the late pictures keep their own (late) times; the stream ends on its
    // arrival with no offset
    assert_eq!(stamps, [0, 33_333, 66_666, 766_666, 1_600_000, 1_633_333]);
}

#[test]
fn a_stream_that_stays_over_1_s_behind_for_200_ms_is_laid_afresh() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 0);
    f.on_video(&rtp(96, 2, 3000, true, IDR), 1_233_333);
    f.on_video(&rtp(96, 3, 6000, true, IDR), 1_433_332);
    assert_eq!(f.counts.relays, 0, "199 999 µs behind is not yet a jump");
    f.on_video(&rtp(96, 4, 9000, true, IDR), 1_433_333);
    assert_eq!(f.counts.relays, 1);
    let q = queued(&shared);
    assert_eq!(q[3], (true, 1_433_333), "laid afresh on its arrival");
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
fn a_first_picture_0_7_s_late_leaves_no_lasting_offset() {
    let (shared, mut f) = feed();
    // the stream's first picture came 0.7 s late: the clock is laid on it
    f.on_video(&rtp(96, 1, 0, true, IDR), 700_000);
    // the next ones are on time: 0.7 s ahead of the clock, past any settling
    // step — laid afresh once, then on time
    f.on_video(&rtp(96, 2, 63_000, true, IDR), 700_010);
    f.on_video(&rtp(96, 3, 66_000, true, IDR), 733_343);
    assert_eq!(f.counts.relays, 1);
    let stamps: Vec<i64> = queued(&shared).iter().map(|u| u.1).collect();
    assert_eq!(stamps, [700_000, 700_010, 733_343]);
}

#[test]
fn a_first_sound_packet_0_7_s_late_leaves_no_lasting_offset() {
    let (shared, mut f) = feed();
    // the first sound came 0.7 s late: the clock is laid on it
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1)), 700_000);
    // then on time: 0.7 s ahead of that clock — laid afresh once, no fill
    f.on_audio(&rtp(96, 2, 30_870, false, &l16(441, 1)), 700_010);
    f.on_audio(&rtp(96, 3, 31_311, false, &l16(441, 1)), 710_010);
    assert_eq!(f.counts.relays, 1);
    assert_eq!(f.counts.filled_frames, 0);
    let p = shared.playout();
    assert_eq!(p.frames(), 3 * 441);
    assert_eq!(p.ts_at(441), Some(700_010));
    assert_eq!(p.ts_at(882), Some(710_010));
}

#[test]
fn both_streams_0_7_s_late_at_the_start_stay_in_step() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 700_000);
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1)), 700_000);
    // on time from here: ONE re-lay of the session's timeline moves both
    f.on_video(&rtp(96, 2, 63_000, true, IDR), 700_010);
    f.on_audio(&rtp(96, 2, 30_870, false, &l16(441, 1)), 700_010);
    assert_eq!(f.counts.relays, 1);
    let picture = queued(&shared)[1].1;
    let sound = shared.playout().ts_at(441);
    assert_eq!((picture, sound), (700_010, Some(700_010)));
}

#[test]
fn a_new_ssrc_lays_its_own_timeline_even_close_to_the_old_one() {
    let (shared, mut f) = feed();
    f.on_video(&rtp_of(7, 96, 1, 0, true, IDR), 0);
    // a new stream whose stamps would sit 0.7 s behind the old timeline:
    // laid on its own arrival, not judged on the old stream's
    f.on_video(&rtp_of(9, 96, 1, 27_000, true, IDR), 1_000_000);
    assert_eq!(queued(&shared)[1], (true, 1_000_000));
    assert_eq!(f.counts.relays, 0);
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
fn a_drift_past_the_threshold_re_lays_both_streams_at_once() {
    let (shared, mut f) = feed();
    // the phone's clock runs 10 % slow: both streams fall behind together
    for k in 0..150u32 {
        let at = i64::from(k) * 100_000;
        let seq = k as u16;
        f.on_video(&rtp(96, seq, k * 8_100, true, IDR), at);
        f.on_audio(&rtp(96, seq, k * 3_969, false, &l16(441, 1)), at + 50_000);
    }
    assert_eq!(f.counts.relays, 1, "one re-lay moves both");
    let picture_lag = 14_900_000 - queued(&shared).last().unwrap().1;
    let sound_lag = 14_950_000 - last_sound_stamp(&shared).unwrap();
    assert_eq!(picture_lag, sound_lag);
}

#[test]
fn a_new_sound_ssrc_continues_the_session_clock_and_leaves_the_picture() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 0);
    f.on_audio(&rtp_of(7, 96, 1, 0, false, &l16(441, 1)), 0);
    // both pause together and run 0.9 s behind their arrival
    f.on_video(&rtp(96, 2, 108_000, true, IDR), 2_100_000);
    f.on_audio(&rtp_of(7, 96, 2, 52_920, false, &l16(441, 1)), 2_100_000);
    // the sound starts a new stream; the picture runs on
    f.on_video(&rtp(96, 3, 111_000, true, IDR), 2_133_333);
    f.on_audio(&rtp_of(9, 96, 1, 777_777, false, &l16(441, 1)), 2_133_333);
    let q = queued(&shared);
    assert_eq!(q[2].1, 1_233_333, "the picture's mapping is untouched");
    assert_eq!(last_sound_stamp(&shared), Some(1_233_333), "in step");
    assert_eq!(f.counts.new_streams, 1);
}

fn video_map() -> StreamMap {
    StreamMap::new(VIDEO_CLOCK)
}

#[test]
fn the_session_offset_settles_to_the_smallest_offset_of_its_first_2_s() {
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    // the first packet arrived 30 ms late
    assert_eq!(t.stamp(&mut m, 0, 1_030_000), (1_030_000, Laid::Anchored));
    // the next shows the true offset: the shared offset is lowered to it
    assert_eq!(t.stamp(&mut m, 3000, 1_033_333), (1_033_333, Laid::Kept));
    assert_eq!(t.stamp(&mut m, 0, 1_031_000), (1_000_000, Laid::Kept));
    // more than 0.5 s ahead is no settling step: the offset is laid afresh
    assert_eq!(
        t.stamp(&mut m, 90_000, 1_100_000),
        (1_100_000, Laid::Relaid)
    );
    // after the settling window a stamp 0.1 s ahead stays so
    assert_eq!(t.stamp(&mut m, 279_000, 3_100_000), (3_200_000, Laid::Kept));
}

#[test]
fn the_settling_step_and_window_are_taken_up_to_their_bounds() {
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    t.stamp(&mut m, 0, 500_000);
    assert_eq!(
        t.stamp(&mut m, 0, 0),
        (0, Laid::Kept),
        "a step of exactly 0.5 s"
    );
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    t.stamp(&mut m, 0, 500_001);
    assert_eq!(t.stamp(&mut m, 0, 0), (0, Laid::Relaid), "one more re-lays");
    // the window ends 2 s after the session's first arrival
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    t.stamp(&mut m, 0, 0);
    assert_eq!(t.stamp(&mut m, 207_000, 2_000_000), (2_000_000, Laid::Kept));
    assert_eq!(t.offset, -300_000);
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    t.stamp(&mut m, 0, 0);
    assert_eq!(t.stamp(&mut m, 207_000, 2_000_001), (2_300_000, Laid::Kept));
    assert_eq!(t.offset, 0);
}

#[test]
fn a_stream_s_own_jump_over_1_s_re_anchors_it_and_no_less() {
    // back exactly 1 s: runs on (1 s behind its arrival is on time)
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    t.stamp(&mut m, 180_000, 2_000_000);
    assert_eq!(t.stamp(&mut m, 90_000, 2_000_000), (1_000_000, Laid::Kept));
    // a tick more: re-anchored on the session's clock as it runs
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    t.stamp(&mut m, 180_000, 2_000_000);
    assert_eq!(
        t.stamp(&mut m, 89_999, 2_000_000),
        (2_000_000, Laid::Reanchored)
    );
    // further on than the time that passed by exactly 1 s: runs on (and,
    // 1 s ahead, re-lays the offset)
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    t.stamp(&mut m, 0, 0);
    assert_eq!(t.stamp(&mut m, 99_000, 100_000), (100_000, Laid::Relaid));
    // a tick more: its own jump
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    t.stamp(&mut m, 0, 0);
    assert_eq!(
        t.stamp(&mut m, 99_001, 100_000),
        (100_000, Laid::Reanchored)
    );
}

#[test]
fn a_late_run_restarts_after_a_packet_less_than_1_s_behind() {
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    t.stamp(&mut m, 0, 0);
    // exactly 1 s behind is on time
    assert_eq!(t.stamp(&mut m, 0, 1_000_000).1, Laid::Kept);
    assert_eq!(t.stamp(&mut m, 0, 1_199_999).1, Laid::Kept);
    assert_eq!(
        t.stamp(&mut m, 0, 1_200_001).1,
        Laid::Kept,
        "held from 1 199 999 only"
    );
    // 0.9 s behind ends the run; the next run counts from its own start
    assert_eq!(t.stamp(&mut m, 27_000, 1_200_002).1, Laid::Kept);
    assert_eq!(t.stamp(&mut m, 27_000, 2_400_000).1, Laid::Kept);
    assert_eq!(t.stamp(&mut m, 27_000, 2_599_999).1, Laid::Kept);
    assert_eq!(
        t.stamp(&mut m, 27_000, 2_600_000),
        (2_600_000, Laid::Relaid)
    );
}

#[test]
fn a_shared_re_lay_moves_the_sound_without_a_fill_or_a_drop() {
    let (shared, mut f) = feed();
    f.on_video(&rtp(96, 1, 0, true, IDR), 700_000);
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1)), 700_000);
    // the PICTURE re-lays the shared offset: the sound's next stamp moved
    f.on_video(&rtp(96, 2, 63_000, true, IDR), 700_010);
    f.on_audio(&rtp(96, 2, 30_870, false, &l16(441, 1)), 700_010);
    assert_eq!((f.counts.filled_frames, f.counts.stale_frames), (0, 0));
    // a new sound stream anchors on the moved offset
    f.on_audio(&rtp_of(9, 96, 1, 5, false, &l16(441, 1)), 720_010);
    assert_eq!(last_sound_stamp(&shared), Some(720_010));
}

#[test]
fn the_picture_s_own_jump_leaves_the_sound_s_fill() {
    let (_shared, mut f) = feed();
    f.on_audio(&rtp(96, 1, 0, false, &l16(441, 1)), 0);
    f.on_video(&rtp(96, 1, 0, true, IDR), 0);
    // the picture's stamps jump 100 s: it alone is re-anchored
    f.on_video(&rtp(96, 2, 9_000_000, true, IDR), 5_000);
    assert_eq!(f.counts.relays, 1);
    // the sound's 10 ms hole is still filled
    f.on_audio(&rtp(96, 2, 882, false, &l16(441, 1)), 20_000);
    assert_eq!(f.counts.filled_frames, 441);
}

#[test]
fn a_jump_on_is_measured_against_the_arrival_time_that_passed_since_the_packet_before() {
    // the packet before arrived at 1 s: 0.1 s passed, the stamps went on
    // 1.1 s — exactly 1 s more than passed: no jump of its own
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    t.stamp(&mut m, 0, 1_000_000);
    assert_eq!(
        t.stamp(&mut m, 99_000, 1_100_000),
        (1_100_000, Laid::Relaid)
    );
    // a tick more is
    let (mut t, mut m) = (SessionTimeline::default(), video_map());
    t.stamp(&mut m, 0, 1_000_000);
    assert_eq!(
        t.stamp(&mut m, 99_001, 1_100_000),
        (1_100_000, Laid::Reanchored)
    );
}
