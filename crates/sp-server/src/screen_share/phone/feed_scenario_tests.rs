//! #364 round 8: the feed driven by the REAL shape of the patched UxPlay's
//! streams — both RTP times are the phone clock (phone NTP + UxPlay's one
//! `remote_clock_offset`, far into the day) × 90 000 / 44 100 mod 2^32 —
//! through timing scenarios a real phone meets. Every one must end in step:
//! the last picture and the last sound stamped with the SAME offset from the
//! phone time they were made at.

use std::sync::Arc;

use super::*;
use crate::screen_share::phone::kind::AIRPLAY;

/// The phone clock at a scenario's start, µs: UxPlay's NTP-based time, so
/// the two streams' 32-bit RTP times are unrelated numbers.
const PHONE0_US: i64 = 1_765_432_109_876_543;
/// The network's own delay, µs.
const BASE_US: i64 = 20_000;
/// A scenario's length, µs.
const END_US: i64 = 8_000_000;
/// One sound packet: 441 frames, 10 ms.
const SOUND_FRAMES: usize = 441;
const IDR: &[u8] = &[0x65, 0x88, 0x84, 0x00];

fn video_ts(phone_us: i64) -> u32 {
    (i128::from(phone_us) * 90_000 / 1_000_000) as u32
}

fn audio_ts(phone_us: i64) -> u32 {
    (i128::from(phone_us) * 44_100 / 1_000_000) as u32
}

fn rtp(ssrc: u32, seq: u16, ts: u32, marker: bool, payload: &[u8]) -> Vec<u8> {
    let mut d = vec![0x80, (u8::from(marker) << 7) | 96];
    d.extend_from_slice(&seq.to_be_bytes());
    d.extend_from_slice(&ts.to_be_bytes());
    d.extend_from_slice(&ssrc.to_be_bytes());
    d.extend_from_slice(payload);
    d
}

/// One packet: when it arrives, its stream, the phone time its RTP time
/// carries (µs since the scenario's start, before [`PHONE0_US`]) and the
/// phone time it was made at (they differ only after UxPlay re-lays its
/// own offset), its SSRC.
#[derive(Clone, Copy, Debug)]
struct Ev {
    at: i64,
    video: bool,
    stamped: i64,
    made: i64,
    ssrc: u32,
}

/// Pictures every 1/30 s and sound every 10 ms over [0, END_US) of phone
/// time; `arrive(video, made)` says when each arrives (`None`: never).
fn streams(mut arrive: impl FnMut(bool, i64) -> Option<i64>) -> Vec<Ev> {
    let mut ev = Vec::new();
    for k in 0.. {
        let made = k * 1_000_000 / 30;
        if made >= END_US {
            break;
        }
        if let Some(at) = arrive(true, made) {
            ev.push(Ev {
                at,
                video: true,
                stamped: made,
                made,
                ssrc: 7,
            });
        }
    }
    for j in 0.. {
        let made = j * 10_000;
        if made >= END_US {
            break;
        }
        if let Some(at) = arrive(false, made) {
            ev.push(Ev {
                at,
                video: false,
                stamped: made,
                made,
                ssrc: 9,
            });
        }
    }
    ev
}

/// What a scenario ended with.
#[derive(Debug)]
struct End {
    relays: u64,
    /// The last picture's stamp − the phone time it was made at, µs.
    picture: i64,
    /// The last sound packet's stamp − the phone time it was made at, µs.
    sound: i64,
    /// The last picture's stamp − its arrival, µs.
    picture_ahead: i64,
    sessions: u64,
    /// Every picture's stamp − the phone time it was made at, in order.
    pictures: Vec<i64>,
}

impl End {
    fn lip_us(&self) -> i64 {
        self.picture - self.sound
    }
}

/// Run the events in arrival order (a tick before each, as the receiver's
/// 100 ms tick would have come).
fn run(phone0: i64, mut ev: Vec<Ev>) -> End {
    ev.sort_by_key(|e| (e.at, !e.video));
    let shared = Arc::new(ShareShared::default());
    let mut f = Feed::new(shared.clone(), AIRPLAY);
    let (mut vseq, mut aseq) = (1u16, 1u16);
    let (mut vssrc, mut assrc) = (0u32, 0u32);
    let mut picture = (0, 0);
    let mut pictures = Vec::new();
    let mut sound = None;
    for e in ev {
        f.tick(e.at);
        let phone = phone0 + e.stamped;
        if e.video {
            if e.ssrc != vssrc {
                vseq = 1;
                vssrc = e.ssrc;
            }
            f.on_video(&rtp(e.ssrc, vseq, video_ts(phone), true, IDR), e.at);
            vseq = vseq.wrapping_add(1);
            let mut v = shared.video();
            let mut last = None;
            while let Some((_, au)) = v.next_to_decode() {
                last = Some(au.ts_us);
            }
            if let Some(ts) = last {
                picture = (ts - e.made, ts - e.at);
                pictures.push(ts - e.made);
            }
        } else {
            if e.ssrc != assrc {
                aseq = 1;
                assrc = e.ssrc;
            }
            let pcm: Vec<u8> = (0..SOUND_FRAMES * 2)
                .flat_map(|_| 1i16.to_be_bytes())
                .collect();
            f.on_audio(&rtp(e.ssrc, aseq, audio_ts(phone), false, &pcm), e.at);
            aseq = aseq.wrapping_add(1);
            let p = shared.playout();
            if let Some(ts) = p.ts_at(p.produced().saturating_sub(SOUND_FRAMES as u64)) {
                sound = Some(ts - e.made);
            }
        }
    }
    End {
        relays: f.counts.relays,
        picture: picture.0,
        sound: sound.expect("sound was stamped"),
        picture_ahead: picture.1,
        sessions: f.counts.sessions,
        pictures,
    }
}

/// In step: the mappings' rounding (a 90 kHz and a 44.1 kHz tick) is all.
fn assert_in_step(name: &str, end: &End) {
    assert!(
        end.lip_us().abs() <= 40,
        "{name}: picture and sound {} µs apart ({end:?})",
        end.lip_us()
    );
}

#[test]
fn both_on_time_stay_in_step_with_no_re_lay() {
    let end = run(PHONE0_US, streams(|_, made| Some(made + BASE_US)));
    assert_in_step("on time", &end);
    assert_eq!(end.relays, 0);
    assert!(end.picture_ahead.abs() <= 40, "{end:?}");
}

#[test]
fn a_late_first_picture_with_its_backlog_stays_in_step() {
    // the first IDR takes 0.3 s / 0.7 s; the pictures queued behind it come
    // in a burst with it; the sound runs on time from the start
    for late in [300_000, 700_000, 1_200_000] {
        let end = run(
            PHONE0_US,
            streams(|video, made| {
                Some(if video {
                    (made + BASE_US).max(late + BASE_US)
                } else {
                    made + BASE_US
                })
            }),
        );
        assert_in_step(&format!("picture's first {late} µs late"), &end);
        // a backlog over 1 s re-lays the offset on its first packet and back
        // on the first one that then stands over 1 s ahead: two at most,
        // and the session ends at most 1 s later than it began
        assert!(end.relays <= 2, "{late}: {end:?}");
        assert!(
            (-40..=1_000_000).contains(&end.picture_ahead),
            "{late}: {end:?}"
        );
    }
}

#[test]
fn a_late_first_packet_that_opens_the_session_stays_in_step() {
    // the session's FIRST packet (the IDR) came late, the rest on time
    for late in [300_000, 700_000, 1_200_000] {
        let end = run(
            PHONE0_US,
            streams(|video, made| {
                if made == 0 && video {
                    Some(late)
                } else if made < 40_000 {
                    // nothing else before it
                    Some(late + made + 1)
                } else {
                    Some(made + BASE_US)
                }
            }),
        );
        assert_in_step(&format!("first packet {late} µs late"), &end);
    }
}

#[test]
fn one_stream_late_at_start_stays_in_step() {
    // the sound starts 3 s in, its first 0.3 / 0.7 / 1.2 s arriving at once
    for late in [300_000, 700_000, 1_200_000] {
        let end = run(
            PHONE0_US,
            streams(|video, made| {
                if video {
                    Some(made + BASE_US)
                } else if made < 3_000_000 {
                    None
                } else {
                    Some((made + BASE_US).max(3_000_000 + late + BASE_US))
                }
            }),
        );
        assert_in_step(&format!("sound's first {late} µs late"), &end);
    }
}

#[test]
fn a_stall_of_both_stays_in_step() {
    // both stall 1.5 s at 3 s: what was made meanwhile arrives at once
    let end = run(
        PHONE0_US,
        streams(|_, made| {
            Some(if (3_000_000..4_500_000).contains(&made) {
                4_500_000 + BASE_US
            } else {
                made + BASE_US
            })
        }),
    );
    assert_in_step("both stall", &end);
    assert!(end.picture_ahead.abs() <= 1_000_000, "{end:?}");
}

#[test]
fn a_stall_of_one_stays_in_step() {
    for stalled_video in [true, false] {
        let end = run(
            PHONE0_US,
            streams(|video, made| {
                Some(
                    if video == stalled_video && (3_000_000..4_500_000).contains(&made) {
                        4_500_000 + BASE_US
                    } else {
                        made + BASE_US
                    },
                )
            }),
        );
        assert_in_step(&format!("video stalls: {stalled_video}"), &end);
        assert!(end.picture_ahead.abs() <= 1_000_000, "{end:?}");
    }
}

#[test]
fn a_drift_of_the_phone_clock_stays_in_step() {
    // the phone's clock runs 15 % slow against the PC's: 1.2 s in 8 s
    let end = run(
        PHONE0_US,
        streams(|_, made| Some(made + made * 15 / 100 + BASE_US)),
    );
    assert_in_step("drift", &end);
    assert!(end.relays >= 1, "{end:?}");
    assert!(end.picture_ahead.abs() <= 1_000_000, "{end:?}");
}

#[test]
fn a_wrap_of_either_rtp_clock_stays_in_step() {
    // the picture's 90 kHz clock wraps 4 s in; then the sound's 44.1 kHz one
    let video_wrap = (1i64 << 32) * 1_000_000 / 90_000 * 37;
    let audio_wrap = (1i64 << 32) * 1_000_000 / 44_100 * 19;
    for phone0 in [video_wrap - 4_000_000, audio_wrap - 4_000_000] {
        let end = run(phone0, streams(|_, made| Some(made + BASE_US)));
        assert_in_step(&format!("wrap at {phone0}"), &end);
        assert_eq!(end.relays, 0, "{end:?}");
    }
}

#[test]
fn uxplay_re_laying_its_own_offset_by_over_1_s_re_lays_both_once() {
    // 4 s in, UxPlay's remote_clock_offset is laid afresh: both streams'
    // stamps jump by the same 5 s (forward or back) while time runs on
    for jump in [5_000_000, -5_000_000] {
        let mut ev = streams(|_, made| Some(made + BASE_US));
        for e in &mut ev {
            if e.made >= 4_000_000 {
                e.stamped += jump;
            }
        }
        let end = run(PHONE0_US, ev);
        assert_in_step(&format!("UxPlay jump {jump}"), &end);
        assert_eq!(end.relays, 1, "{jump}: {end:?}");
        assert!(end.picture_ahead.abs() <= 40_000, "{end:?}");
    }
}

#[test]
fn uxplay_re_laying_its_offset_by_less_than_1_s_moves_both_alike() {
    let mut ev = streams(|_, made| Some(made + BASE_US));
    for e in &mut ev {
        if e.made >= 4_000_000 {
            e.stamped += 300_000;
        }
    }
    let end = run(PHONE0_US, ev);
    assert_in_step("UxPlay jump 0.3 s", &end);
    assert_eq!(end.relays, 0, "{end:?}");
}

#[test]
fn new_ssrcs_keep_the_session_timeline() {
    // 4 s in UxPlay's pipelines start again: new SSRCs, sequence numbers
    // from 1, the stamps on the same phone clock; then each again alone
    for (video_at, audio_at) in [(4_000_000, 4_000_000), (4_000_000, 6_000_000)] {
        let mut ev = streams(|_, made| Some(made + BASE_US));
        for e in &mut ev {
            if (e.video && e.made >= video_at) || (!e.video && e.made >= audio_at) {
                e.ssrc += 100;
            }
        }
        let end = run(PHONE0_US, ev);
        assert_in_step("new SSRCs", &end);
        assert_eq!(end.relays, 0, "{end:?}");
    }
}

#[test]
fn a_released_session_claimed_again_stays_in_step() {
    // the phone stops 3.5 s (the session ends after 3 s), then casts again
    // with a stamp that ran on
    let end = run(
        PHONE0_US,
        streams(|_, made| {
            if (2_000_000..5_500_000).contains(&made) {
                None
            } else {
                Some(made + BASE_US)
            }
        }),
    );
    assert_in_step("re-claimed", &end);
    assert_eq!(end.sessions, 2, "{end:?}");
    assert_eq!(end.relays, 0, "{end:?}");
}

#[test]
fn a_stall_backlog_of_one_stream_is_late_never_a_jump() {
    // the picture stalls 3.0–4.5 s; its 45 pictures then arrive 5 ms apart
    // while the sound runs on time between them: the backlog is late data
    // (older than the sound's newest stamp), keeps its own times and is
    // dropped as late downstream, never fast-forwarded by a re-lay
    let mut late = 0;
    let end = run(
        PHONE0_US,
        streams(|video, made| {
            Some(if video && (3_000_000..4_500_000).contains(&made) {
                late += 1;
                4_500_000 + BASE_US + late * 5_000
            } else {
                made + BASE_US
            })
        }),
    );
    assert_in_step("one stream's backlog", &end);
    assert_eq!(end.relays, 0, "{end:?}");
    // every picture, the backlog's too, on the one offset the sound has
    for (i, p) in end.pictures.iter().enumerate() {
        assert!(
            (p - end.sound).abs() <= 40,
            "picture {i}: {p} vs {}",
            end.sound
        );
    }
}
