//! #364: UxPlay's two RTP streams → one share session (`ShareShared`).
//!
//! - **The session:** the first packet while nobody shares claims the share
//!   for [`SHARER_NAME`] on the LAN path; 3 s with no packet
//!   ([`IDLE_END_US`]) releases it. While a notebook shares, the phone is
//!   refused (counted by the share), and asked again at most every 2 s.
//! - **Stamps — lipsync by construction** (ROZHODNUTÉ #364 round 7: rules
//!   of each stream's own kept leaking lipsync): ONE session timeline
//!   ([`SessionTimeline`]) holds ONE offset, phone time → local time, and
//!   both streams stand on it; each stream keeps only its RTP → phone-time
//!   mapping ([`StreamMap`], video 90 kHz, sound 44.1 kHz), anchored at its
//!   first packet onto the session's phone clock as it runs then (the
//!   session's first packet: its arrival). UxPlay hands both streams out at
//!   their presentation times, so arrival is the common clock the share's
//!   picture placement needs (#360).
//!   - **Continuous decisions move the SHARED offset**, so the picture and
//!     the sound always move together: in the session's first 2 s
//!     ([`SETTLE_US`]) a stamp up to [`MAX_SETTLE_STEP_US`] ahead of its
//!     arrival lowers the offset to it; a stamp more than that ahead re-lays
//!     the offset on it at once; a stream's stamps more than 1 s
//!     ([`MAX_FILL_US`]) BEHIND their arrival re-lay it only once that held
//!     over [`BEHIND_FOR_US`] of that stream's arrivals — a Wi-Fi stall's
//!     late packets arrive together over loopback within milliseconds, keep
//!     their own (late) times and are dropped as late, never fast-forwarded.
//!     A phone clock drifting a whole second re-lays both at the same
//!     instant (`relays`).
//!   - **A discontinuity of ONE stream re-anchors only that stream** onto
//!     the session's phone clock as it runs: a new SSRC (`new_streams`), or
//!     its own stamps jumping against its previous one — more than 1 s back,
//!     or more than 1 s further on than the arrival time that passed (a
//!     pause whose stamps run on, or late packets, are no jump). Counted in
//!     `relays`.
//!   - Residuals: a stream whose FIRST packet comes late while the other's
//!     is on time is anchored late by that much (UxPlay starts both
//!     together); an offset under 0.5 s that appears after the settling
//!     window stays until the next re-lay.
//! - **Sound:** L16 big-endian stereo → `f32`; a hole in the RTP stamps (a
//!   lost packet) is filled with silence of exactly its length (the buffer
//!   fades around it), sound at or behind the stamps already taken is
//!   dropped; a hole or overlap over 1 s is neither filled nor dropped (the
//!   next frame's stamp is forgotten, NO timeline moves), and so is the
//!   first packet after any re-lay or re-anchor.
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

/// What a stamp did to the timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Laid {
    /// The stream ran on (a settling step included).
    Kept,
    /// The stream's first packet (after a session claim or a new SSRC).
    Anchored,
    /// The SHARED offset was laid afresh: both streams moved.
    Relaid,
    /// This stream's own stamps jumped: its mapping alone re-anchored.
    Reanchored,
}

/// One stream's RTP → phone-time mapping (module doc).
#[derive(Clone, Copy, Debug)]
pub struct StreamMap {
    rate: i64,
    unwrap: Unwrap,
    /// (RTP ticks, phone time µs) it is anchored at.
    anchor: Option<(i64, i64)>,
    /// Its previous packet: (arrival, phone time), µs.
    prev: Option<(i64, i64)>,
    /// Since when (arrival, µs) its stamps are over 1 s behind their arrival.
    behind_since: Option<i64>,
}

impl StreamMap {
    pub fn new(rate: i64) -> Self {
        Self {
            rate,
            unwrap: Unwrap::default(),
            anchor: None,
            prev: None,
            behind_since: None,
        }
    }

    /// Forget the stream (a new SSRC): its next packet anchors it afresh.
    pub fn forget(&mut self) {
        *self = Self::new(self.rate);
    }
}

/// The session's ONE timeline: local time = phone time + offset (module doc).
#[derive(Clone, Copy, Debug, Default)]
pub struct SessionTimeline {
    offset: i64,
    /// The session's first arrival: its settling window starts there.
    started: Option<i64>,
    /// The newest packet of either stream: (arrival, phone time), µs.
    last: Option<(i64, i64)>,
}

impl SessionTimeline {
    /// The stamp of `stream`'s RTP time `ts` that arrived at `arrival`.
    pub fn stamp(&mut self, stream: &mut StreamMap, ts: u32, arrival: i64) -> (i64, Laid) {
        let ticks = stream.unwrap.next(ts);
        let started = *self.started.get_or_insert(arrival);
        let Some((ticks0, phone0)) = stream.anchor else {
            return (self.anchor(stream, ticks, arrival), Laid::Anchored);
        };
        let phone = phone0 + (ticks - ticks0) * 1_000_000 / stream.rate;
        if stream.prev.is_some_and(|(at, prev)| {
            prev - phone > MAX_FILL_US || phone - prev > arrival - at + MAX_FILL_US
        }) {
            return (self.anchor(stream, ticks, arrival), Laid::Reanchored);
        }
        stream.prev = Some((arrival, phone));
        self.last = Some((arrival, phone));
        let stamp = phone + self.offset;
        let ahead = stamp - arrival;
        if arrival - started <= SETTLE_US && (1..=MAX_SETTLE_STEP_US).contains(&ahead) {
            self.offset -= ahead;
            stream.behind_since = None;
            return (arrival, Laid::Kept);
        }
        if ahead > MAX_SETTLE_STEP_US {
            return (self.relay(stream, phone, arrival), Laid::Relaid);
        }
        if -ahead <= MAX_FILL_US {
            stream.behind_since = None;
            return (stamp, Laid::Kept);
        }
        let since = *stream.behind_since.get_or_insert(arrival);
        if arrival - since >= BEHIND_FOR_US {
            return (self.relay(stream, phone, arrival), Laid::Relaid);
        }
        (stamp, Laid::Kept)
    }

    /// Anchor `stream` at this packet on the session's phone clock as it
    /// runs now: its stamp.
    fn anchor(&mut self, stream: &mut StreamMap, ticks: i64, arrival: i64) -> i64 {
        // the session's very first packet: the phone clock starts at its
        // arrival (the offset is 0 then)
        let phone = match self.last {
            Some((at, phone)) => phone + (arrival - at),
            None => arrival,
        };
        stream.anchor = Some((ticks, phone));
        stream.prev = Some((arrival, phone));
        stream.behind_since = None;
        self.last = Some((arrival, phone));
        phone + self.offset
    }

    /// Lay the shared offset on this packet: its stamp is its arrival.
    fn relay(&mut self, stream: &mut StreamMap, phone: i64, arrival: i64) -> i64 {
        self.offset = arrival - phone;
        stream.behind_since = None;
        arrival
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
    timeline: SessionTimeline,
    video_map: StreamMap,
    audio_map: StreamMap,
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
            timeline: SessionTimeline::default(),
            video_map: StreamMap::new(VIDEO_CLOCK),
            audio_map: StreamMap::new(i64::from(AUDIO_RATE)),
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
                self.timeline = SessionTimeline::default();
                self.video_map.forget();
                self.audio_map.forget();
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
            self.video_map.forget();
        }
        self.video_ssrc = Some(p.ssrc);
        self.depay.push(&p, &mut self.events);
        let (ts_us, laid) = self
            .timeline
            .stamp(&mut self.video_map, p.timestamp, now_us);
        self.note(laid, false);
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
            self.audio_map.forget();
            self.audio_next = None;
        }
        self.audio_ssrc = Some(p.ssrc);
        let (ts_us, laid) = self
            .timeline
            .stamp(&mut self.audio_map, p.timestamp, now_us);
        self.note(laid, true);
        let frames = (p.payload.len() / FRAME_BYTES) as i64;
        let frame_us = |n: i64| n * 1_000_000 / i64::from(AUDIO_RATE);
        let mut skip = 0usize;
        if let Some(next_us) = self.audio_next {
            let ahead = ts_us - next_us;
            if !(-MAX_FILL_US..=MAX_FILL_US).contains(&ahead) {
                // a hole or an overlap too long to fill or drop: neither,
                // and no timeline moves
                warn!(
                    jump_ms = ahead / 1000,
                    "airplay: a sound hole over 1 s — not filled"
                );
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

    /// What a stamp did: a re-lay (both streams) or a re-anchor is counted;
    /// one that moved the sound's stamps forgets its next frame's stamp (no
    /// fill across it).
    fn note(&mut self, laid: Laid, sound: bool) {
        match laid {
            Laid::Kept | Laid::Anchored => return,
            Laid::Relaid => {
                warn!(
                    sound,
                    "airplay: the session's timeline is laid afresh (both streams)"
                );
            }
            Laid::Reanchored => {
                warn!(
                    sound,
                    "airplay: a stream's own stamps jumped — it is anchored afresh"
                );
            }
        }
        self.counts.relays += 1;
        if laid == Laid::Relaid || sound {
            self.audio_next = None;
        }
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

#[cfg(test)]
#[path = "feed_scenario_tests.rs"]
mod scenario_tests;
