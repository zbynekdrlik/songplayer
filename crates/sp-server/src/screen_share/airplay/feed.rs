//! #364: UxPlay's two RTP streams → one share session (`ShareShared`).
//!
//! - **The session:** the first packet while nobody shares claims the share
//!   for [`SHARER_NAME`] on the LAN path; 3 s with no packet
//!   ([`IDLE_END_US`]) releases it. While a notebook shares, the phone is
//!   refused (counted by the share), and asked again at most every 2 s.
//! - **Stamps — ONE arrival timeline rule for both streams** ([`Timeline`],
//!   #364 round 6: two clocks with their own rules kept leaking lipsync):
//!   each stream's RTP clock (video 90 kHz, sound 44.1 kHz) is laid on
//!   SongPlayer's clock at the smallest arrival offset it showed in its
//!   first 2 s, lowered by at most [`MAX_SETTLE_STEP_US`] a packet
//!   ([`StreamClock`]); UxPlay hands both streams out at their presentation
//!   times, so arrival is the common clock the share's picture placement
//!   needs (one capture clock for sound and picture, #360). The clock is
//!   laid afresh on a jump in the stream's own stamps ([`JumpWatch`]): a
//!   stamp more than [`MAX_SETTLE_STEP_US`] AHEAD of its arrival (the most
//!   the settling lowers by, so no 0.5–1 s offset is left between the two:
//!   a first packet 0.7 s late) or more than 1 s ([`MAX_FILL_US`]) back
//!   from the packet before, at once; one more than 1 s BEHIND its arrival
//!   only once that holds over [`BEHIND_FOR_US`] of arrivals — a Wi-Fi
//!   stall's late packets arrive together over loopback within
//!   milliseconds, keep their own (late) times and are dropped as late,
//!   never fast-forwarded. Residual: an offset under 0.5 s that appears
//!   AFTER the settling window (a stream's arrival suddenly earlier by
//!   less than that) stays until the next re-lay. A phone clock drifting a
//!   whole second from SongPlayer's (hours) re-lays each stream on its own.
//! - **Sound:** L16 big-endian stereo → `f32`; on top of its timeline, a
//!   hole in the RTP stamps (a lost packet) is filled with silence of
//!   exactly its length (the buffer fades around it), sound at or behind
//!   the stamps already taken is dropped, a hole or overlap over 1 s lays
//!   the timeline afresh on that packet; every re-lay forgets the next
//!   frame's stamp (no fill across it) and counts in `relays`.
//! - **Picture:** [`H264Depay`]'s Annex B units, key flag included; each
//!   unit stamped at its own RTP time. A unit the depacketizer dropped, or a
//!   restart of the depacketizer (a new SSRC or a far jump of the sequence),
//!   makes the share's queue wait for a key unit (`ShareShared::video_gap`).
//!   A new SSRC lays its timeline afresh; a loss of packets whose stamps run
//!   on keeps it.

use std::sync::Arc;

use sp_core::screen_share::{AUDIO_CHANNELS, AudioHello, Hello, VideoHello};
use tracing::{info, warn};

use super::h264_depay::{Event, Events, H264Depay};
use super::rtp::{self, Unwrap};
use crate::screen_share::ShareShared;
use crate::screen_share::audio_stage::SharePath;
use crate::screen_share::video::AccessUnit;

/// The sharer's name on the share's status and log.
pub const SHARER_NAME: &str = "iPhone / iPad (AirPlay)";
/// The RTP clock of `rtph264pay`.
pub const VIDEO_CLOCK: i64 = 90_000;
/// UxPlay's L16 sound (`-artp`: S16BE, 44.1 kHz, stereo).
pub const AUDIO_RATE: u32 = 44_100;
/// No packet for this long ends the session, µs.
pub const IDLE_END_US: i64 = 3_000_000;
/// A refused claim is asked again after this long, µs.
pub const REFUSED_RETRY_US: i64 = 2_000_000;
/// How long a stream's clock keeps lowering its offset, µs.
pub const SETTLE_US: i64 = 2_000_000;
/// The most one packet lowers a settling offset, µs: a larger step is a
/// jump in the stream's own stamps, never a first packet that came late.
pub const MAX_SETTLE_STEP_US: i64 = 500_000;
/// One L16 stereo frame, bytes (two channels of two bytes).
pub const FRAME_BYTES: usize = 4;
/// A stamp over [`MAX_FILL_US`] behind its arrival for this long
/// (arrival time, µs) is a jump; a shorter run is a burst of late packets.
pub const BEHIND_FOR_US: i64 = 200_000;
/// A sound hole longer than this re-lays the clock instead of filling, µs.
pub const MAX_FILL_US: i64 = 1_000_000;

/// One RTP clock laid on SongPlayer's (µs).
#[derive(Clone, Copy, Debug)]
pub struct StreamClock {
    rate: i64,
    unwrap: Unwrap,
    /// (first arrival, the smallest `arrival - rtp time` seen while settling)
    anchor: Option<(i64, i64)>,
}

impl StreamClock {
    pub fn new(rate: i64) -> Self {
        Self {
            rate,
            unwrap: Unwrap::default(),
            anchor: None,
        }
    }

    fn rtp_us(&self, ticks: i64) -> i64 {
        ticks * 1_000_000 / self.rate
    }

    /// The stamp of RTP time `ts` that arrived at `arrival_us`.
    pub fn stamp(&mut self, ts: u32, arrival_us: i64) -> i64 {
        let ticks = self.unwrap.next(ts);
        let rtp_us = self.rtp_us(ticks);
        let offset = arrival_us - rtp_us;
        let anchor = self.anchor.get_or_insert((arrival_us, offset));
        let lower = anchor.1 - offset;
        if arrival_us - anchor.0 <= SETTLE_US && (1..=MAX_SETTLE_STEP_US).contains(&lower) {
            anchor.1 = offset;
        }
        rtp_us + anchor.1
    }

    /// Forget the stream (a new session, or a jump).
    pub fn reset(&mut self) {
        *self = Self::new(self.rate);
    }
}

/// Whether a stamp is a jump in its stream's own stamps (module doc), on
/// the stamps and arrivals of one clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct JumpWatch {
    /// The packet before's stamp, µs.
    last: Option<i64>,
    /// Since when (arrival, µs) every stamp is over 1 s behind its arrival.
    behind_since: Option<i64>,
}

impl JumpWatch {
    /// The stamp of a packet that arrived at `arrival`: a jump (`true`)?
    pub fn jumped(&mut self, stamp: i64, arrival: i64) -> bool {
        let back = self.last.is_some_and(|l| l - stamp > MAX_FILL_US);
        self.last = Some(stamp);
        if back || stamp - arrival > MAX_SETTLE_STEP_US {
            return true;
        }
        if arrival - stamp <= MAX_FILL_US {
            self.behind_since = None;
            return false;
        }
        let since = *self.behind_since.get_or_insert(arrival);
        arrival - since >= BEHIND_FOR_US
    }

    /// The clock was laid afresh: `stamp` is the packet's new stamp.
    pub fn laid_at(&mut self, stamp: i64) {
        *self = Self {
            last: Some(stamp),
            behind_since: None,
        };
    }
}

/// One RTP stream on SongPlayer's arrival timeline: the settling clock and
/// the jump rule together (module doc), the same for the picture and the
/// sound.
#[derive(Clone, Copy, Debug)]
pub struct Timeline {
    clock: StreamClock,
    jump: JumpWatch,
}

impl Timeline {
    pub fn new(rate: i64) -> Self {
        Self {
            clock: StreamClock::new(rate),
            jump: JumpWatch::default(),
        }
    }

    /// The stamp of RTP time `ts` that arrived at `arrival_us`, and whether
    /// the timeline was laid afresh on it (a jump in the stream's stamps).
    pub fn stamp(&mut self, ts: u32, arrival_us: i64) -> (i64, bool) {
        let stamp = self.clock.stamp(ts, arrival_us);
        if !self.jump.jumped(stamp, arrival_us) {
            return (stamp, false);
        }
        (self.relay_at(ts, arrival_us), true)
    }

    /// Lay the timeline afresh on this packet: its stamp.
    pub fn relay_at(&mut self, ts: u32, arrival_us: i64) -> i64 {
        self.clock.reset();
        let stamp = self.clock.stamp(ts, arrival_us);
        self.jump.laid_at(stamp);
        stamp
    }

    /// Forget the stream (a new session or a new SSRC).
    pub fn reset(&mut self) {
        self.clock.reset();
        self.jump = JumpWatch::default();
    }
}

/// What the feed counted (`status.share.airplay`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FeedCounts {
    pub video_packets: u64,
    pub audio_packets: u64,
    pub bad_packets: u64,
    pub sessions: u64,
    pub refused: u64,
    pub filled_frames: u64,
    pub stale_frames: u64,
    pub relays: u64,
    /// New RTP streams (a new SSRC) inside a session.
    pub new_streams: u64,
}

/// See the module doc.
pub struct Feed {
    shared: Arc<ShareShared>,
    generation: Option<u64>,
    last_packet_us: i64,
    refused_at: Option<i64>,
    depay: H264Depay,
    video_clock: Timeline,
    audio_clock: Timeline,
    /// The next sound frame's stamp, µs.
    audio_next: Option<i64>,
    /// Each stream's SSRC: a new one is a new stream on its own clock.
    video_ssrc: Option<u32>,
    audio_ssrc: Option<u32>,
    events: Events,
    samples: Vec<f32>,
    pub counts: FeedCounts,
}

impl Feed {
    pub fn new(shared: Arc<ShareShared>) -> Self {
        Self {
            shared,
            generation: None,
            last_packet_us: 0,
            refused_at: None,
            depay: H264Depay::default(),
            video_clock: Timeline::new(VIDEO_CLOCK),
            audio_clock: Timeline::new(i64::from(AUDIO_RATE)),
            audio_next: None,
            video_ssrc: None,
            audio_ssrc: None,
            events: Events::default(),
            samples: Vec::new(),
            counts: FeedCounts::default(),
        }
    }

    pub fn generation(&self) -> Option<u64> {
        self.generation
    }

    pub fn depay_counts(&self) -> super::h264_depay::DepayCounts {
        self.depay.counts
    }

    /// The session, claimed now if there is none.
    fn session(&mut self, now_us: i64) -> Option<u64> {
        if let Some(g) = self.generation {
            if self.shared.session().is_some_and(|s| s.generation == g) {
                return Some(g);
            }
            // Ended from outside (a stop): start afresh.
            self.generation = None;
        }
        if self
            .refused_at
            .is_some_and(|t| now_us - t < REFUSED_RETRY_US)
        {
            return None;
        }
        let hello = Hello {
            kind: "hello".to_string(),
            name: SHARER_NAME.to_string(),
            video: VideoHello {
                codec: "avc1".to_string(),
                width: 0,
                height: 0,
            },
            audio: Some(AudioHello {
                rate: AUDIO_RATE,
                channels: AUDIO_CHANNELS as u32,
            }),
        };
        match self.shared.claim_on(&hello, SharePath::Lan) {
            Ok(g) => {
                info!(
                    generation = g,
                    sharer = SHARER_NAME,
                    "airplay: share session started"
                );
                self.counts.sessions += 1;
                self.refused_at = None;
                self.generation = Some(g);
                self.depay.new_session();
                self.video_clock.reset();
                self.audio_clock.reset();
                self.audio_next = None;
                self.video_ssrc = None;
                self.audio_ssrc = None;
                Some(g)
            }
            Err(on) => {
                if self.refused_at.is_none() {
                    warn!(sharing = %on, "airplay: refused — another sharer is on the share");
                }
                self.counts.refused += 1;
                self.refused_at = Some(now_us);
                None
            }
        }
    }

    /// One datagram from the video port.
    pub fn on_video(&mut self, datagram: &[u8], now_us: i64) {
        let Ok(p) = rtp::parse(datagram) else {
            self.counts.bad_packets += 1;
            return;
        };
        self.counts.video_packets += 1;
        self.last_packet_us = now_us;
        let Some(g) = self.session(now_us) else {
            return;
        };
        if self.video_ssrc.is_some_and(|s| s != p.ssrc) {
            self.counts.new_streams += 1;
            self.video_clock.reset();
        }
        self.video_ssrc = Some(p.ssrc);
        self.depay.push(&p, &mut self.events);
        let (ts_us, relaid) = self.video_clock.stamp(p.timestamp, now_us);
        if relaid {
            warn!("airplay: the picture's stamps jumped — its timeline is laid afresh");
            self.counts.relays += 1;
        }
        for e in self.events.0.drain(..) {
            let u = match e {
                Event::Gap => {
                    self.shared.video_gap(g);
                    continue;
                }
                Event::Unit(u) => u,
            };
            // A unit a later packet closed is stamped at its OWN time.
            let back = i64::from(p.timestamp.wrapping_sub(u.timestamp) as i32);
            let au = AccessUnit {
                key: u.key,
                ts_us: ts_us - back * 1_000_000 / VIDEO_CLOCK,
                data: u.data,
            };
            self.shared.push_video(g, au, now_us);
        }
    }

    /// One datagram from the sound port.
    pub fn on_audio(&mut self, datagram: &[u8], now_us: i64) {
        let Ok(p) = rtp::parse(datagram) else {
            self.counts.bad_packets += 1;
            return;
        };
        if p.payload.len() % FRAME_BYTES != 0 {
            self.counts.bad_packets += 1;
            return;
        }
        self.counts.audio_packets += 1;
        self.last_packet_us = now_us;
        let Some(g) = self.session(now_us) else {
            return;
        };
        if self.audio_ssrc.is_some_and(|s| s != p.ssrc) {
            self.counts.new_streams += 1;
            self.audio_clock.reset();
            self.audio_next = None;
        }
        self.audio_ssrc = Some(p.ssrc);
        let (ts_us, relaid) = self.audio_clock.stamp(p.timestamp, now_us);
        if relaid {
            warn!("airplay: the sound's stamps jumped — its timeline is laid afresh");
            self.counts.relays += 1;
            self.audio_next = None;
        }
        let frames = (p.payload.len() / FRAME_BYTES) as i64;
        let frame_us = |n: i64| n * 1_000_000 / i64::from(AUDIO_RATE);
        let mut skip = 0usize;
        if let Some(next_us) = self.audio_next {
            let ahead = ts_us - next_us;
            if !(-MAX_FILL_US..=MAX_FILL_US).contains(&ahead) {
                // a hole or an overlap too long to fill or drop: the
                // timeline is laid afresh on this packet
                warn!(
                    jump_ms = ahead / 1000,
                    "airplay: the sound's stamps jumped — its timeline is laid afresh"
                );
                self.counts.relays += 1;
                let ts_us = self.audio_clock.relay_at(p.timestamp, now_us);
                return self.push_pcm(g, ts_us, p.payload, 0, frames, frame_us);
            }
            let hole = ahead * i64::from(AUDIO_RATE) / 1_000_000;
            match hole.cmp(&0) {
                std::cmp::Ordering::Greater => {
                    self.shared.push_silence(g, next_us, hole as u32);
                    self.counts.filled_frames += hole as u64;
                }
                std::cmp::Ordering::Less => {
                    skip = (-hole).min(frames) as usize;
                    self.counts.stale_frames += skip as u64;
                }
                std::cmp::Ordering::Equal => {}
            }
        }
        self.push_pcm(g, ts_us, p.payload, skip, frames, frame_us);
    }

    fn push_pcm(
        &mut self,
        g: u64,
        ts_us: i64,
        payload: &[u8],
        skip: usize,
        frames: i64,
        frame_us: impl Fn(i64) -> i64,
    ) {
        let end_us = ts_us + frame_us(frames);
        self.audio_next = Some(end_us);
        if skip as i64 >= frames {
            return;
        }
        self.samples.clear();
        self.samples.extend(
            payload[skip * FRAME_BYTES..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| f32::from(i16::from_be_bytes(*b)) / 32_768.0),
        );
        self.shared
            .push_audio(g, ts_us + frame_us(skip as i64), &self.samples);
    }

    /// Called at least every 100 ms: an idle session ends.
    pub fn tick(&mut self, now_us: i64) {
        let Some(g) = self.generation else {
            return;
        };
        if now_us - self.last_packet_us >= IDLE_END_US {
            info!(
                generation = g,
                "airplay: no packets for 3 s — share session ended"
            );
            self.shared.release(g);
            self.generation = None;
        }
    }
}

#[cfg(test)]
#[path = "feed_tests.rs"]
mod tests;
