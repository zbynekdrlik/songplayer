//! #364: a phone's two RTP streams → one share session (`ShareShared`).
//! Written for UxPlay's; what an Android phone's app does otherwise is its
//! [`FeedKind`] (a rate, how long a silence lasts, whose clock).
//!
//! - **The session:** the first packet while nobody shares claims the share
//!   for [`FeedKind::name`] on the LAN path; 3 s with no packet
//!   ([`IDLE_END_US`]) releases it, but never while the phone's mirroring
//!   runs ([`Feed::hold_while`]): a still, silent screen sends nothing, and
//!   the next session would wait for a key picture an iPhone sends only at
//!   the start of its mirroring. While a notebook shares, the phone is
//!   refused (counted by the share), and asked again at most every 2 s.
//! - **Stamps — the phone's own clock** (ROZHODNUTÉ #364 round 8, which
//!   replaced every rule that inferred timing from ARRIVAL): the patched
//!   UxPlay (`scripts/uxplay/patches/0001-…`) stamps BOTH forwarded streams
//!   with the phone-clock time it renders them at (phone NTP + its one
//!   `remote_clock_offset`), and the payloaders (`timestamp-offset=0
//!   perfect-rtptime=false`) send that time × 90 000 / × 44 100 mod 2^32.
//!   In units of 1 / [`UNITS_PER_S`] s (a video tick is 49, a sound tick
//!   100) both RTP times are therefore the SAME clock mod 2^32 units
//!   (973.9 s): each stamp is unwrapped to the value nearest the session's
//!   newest one ([`SessionTimeline`]), so picture and sound stand on one
//!   axis whatever their unrelated 32-bit numbers.
//!   - **ONE offset**, phone time → local time, is set once, at the
//!     session's first packet, from its arrival. Arrival never moves it
//!     again, so picture and sound keep the phone's own relation exactly
//!     (lipsync by construction), and the phone's drift against the PC
//!     moves both alike.
//!   - **One rule**: a stamp more than [`RELAY_US`] (1 s) off its arrival,
//!     either way and in either stream, re-lays that single offset on it for
//!     both (UxPlay re-laying its own offset, a phone clock drifted a whole
//!     second; counted in `relays`) — judged only on a stamp at or past the
//!     session's NEWEST phone time. An older one is late data (a stalled
//!     stream's backlog between the other stream's on-time packets): it keeps
//!     its own time, is dropped as late downstream and never re-lays. Only
//!     when nothing reached the newest time for over 1 s of arrivals (UxPlay
//!     laid its offset BACK) is an older stamp judged too.
//!   - A new SSRC (UxPlay's pipeline started again, `new_streams`) restarts
//!     the depacketizer and forgets the sound's continuity, never the
//!     timeline: its stamps are on the same phone clock.
//! - **Sound:** L16 big-endian stereo → `f32`. The stamps are the phone's
//!   NTP time, so they step a tick or so against the frames (UxPlay
//!   re-anchors its sound clock at every sync packet, `rtpL16pay` truncates a
//!   split's time): a hole or overlap under [`JITTER_FRAMES`] (half an
//!   AAC-ELD frame) is no loss — the sound runs on continuous, the next stamp
//!   re-seated on the packet's own end (a steady rate difference between the
//!   phone's sound clock and its NTP time never adds up). A larger hole (a
//!   lost frame) is filled with silence of exactly its length (the buffer
//!   fades around it); sound at or behind the stamps already taken is dropped
//!   until the stamps are new again (the next frame's stamp never moves
//!   back); a hole or overlap over 1 s is neither filled nor dropped (the
//!   next frame's stamp is forgotten, NO timeline moves), and so is the
//!   first packet after a re-lay or a new sound stream. Every join that is
//!   not continuous — a drop, a lost piece under [`JITTER_FRAMES`] (at least
//!   [`SPLICE_MIN_FRAMES`]), a jump over 1 s, a re-lay, a new sound stream —
//!   is faded across (`ShareShared::splice_audio`), as a fill is; the
//!   stamps' own tick steps are not.
//! - **Picture:** [`H264Depay`]'s Annex B units, key flag included; each
//!   unit stamped at its own RTP time. A unit the depacketizer dropped, or a
//!   restart of the depacketizer (a new SSRC or a far jump of the sequence),
//!   makes the share's queue wait for a key unit (`ShareShared::video_gap`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sp_core::screen_share::{AUDIO_CHANNELS, AudioHello, Hello, VideoHello};
use tracing::{info, warn};

use super::h264_depay::{Event, Events, H264Depay};
use super::kind::FeedKind;
use super::lipsync::Lipsync;
use super::rtp;
use super::tally::{CastTally, Losses};
use crate::screen_share::ShareShared;
use crate::screen_share::audio_stage::SharePath;
use crate::screen_share::video::AccessUnit;

/// The RTP clock of `rtph264pay`.
pub const VIDEO_CLOCK: i64 = 90_000;
/// UxPlay's L16 sound (`-artp`: S16BE, 44.1 kHz, stereo).
pub const AUDIO_RATE: u32 = 44_100;
/// No packet for this long ends the session, µs.
pub const IDLE_END_US: i64 = 3_000_000;
/// A refused claim is asked again after this long, µs.
pub const REFUSED_RETRY_US: i64 = 2_000_000;
/// One L16 stereo frame, bytes (two channels of two bytes).
pub const FRAME_BYTES: usize = 4;
/// A sound hole or overlap longer than this is neither filled nor dropped, µs.
pub const MAX_FILL_US: i64 = 1_000_000;
/// A stamp further than this from its arrival re-lays the offset, µs.
pub const RELAY_US: i64 = 1_000_000;
/// Two streams whose first stamps lie further apart than this have offsets of
/// their own, µs; closer ones share a clock and one of them came late (a
/// random offset spans hours).
pub const OWN_OFFSET_US: i64 = 30_000_000;
/// A sound hole or overlap under this many frames is the stamps' own jitter
/// (half an AAC-ELD frame of 480): the sound runs on continuous.
pub const JITTER_FRAMES: i64 = 240;
/// A hole under [`JITTER_FRAMES`] of at least this many frames is a lost
/// piece of a packet (an L16 split's remainder is tens of frames), never the
/// stamps' own 1–2-tick step: the sound joins at a splice.
pub const SPLICE_MIN_FRAMES: i64 = 8;
/// The common clock of both RTP times: the least common multiple of
/// 90 000 and 44 100 Hz, so a tick of either is a whole number of units.
pub const UNITS_PER_S: i64 = 4_410_000;
/// Units per tick of the picture's 90 kHz clock.
pub const VIDEO_UNITS: i64 = UNITS_PER_S / VIDEO_CLOCK;
/// Units per tick of the sound's 44.1 kHz clock.
pub const AUDIO_UNITS: i64 = UNITS_PER_S / AUDIO_RATE as i64;

/// What a stamp did to the timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Laid {
    /// Placed by the offset as it stands.
    Kept,
    /// Older than the session's newest stamp: late data, placed by the
    /// offset as it stands, never judged.
    Late,
    /// The session's first packet: the offset is set from its arrival.
    Anchored,
    /// More than [`RELAY_US`] off its arrival: the offset was laid afresh on
    /// it (both streams move).
    Relaid,
}

/// The session's ONE timeline: local time = phone time + offset (module doc).
#[derive(Clone, Copy, Debug)]
pub struct SessionTimeline {
    units_per_s: i64,
    /// Local µs − phone µs.
    offset: i64,
    /// The newest phone time (units; each stamp unwraps nearest it) and
    /// when it arrived (µs).
    newest: Option<(i64, i64)>,
}

impl SessionTimeline {
    /// A timeline in units of 1 / `units_per_s` s.
    pub fn new(units_per_s: i64) -> Self {
        Self {
            units_per_s,
            offset: 0,
            newest: None,
        }
    }

    /// How far a `stamp` of this timeline was ahead of its `arrival`, but for
    /// the offset: the same measure across a re-lay.
    fn ahead(&self, stamp: i64, arrival: i64) -> i64 {
        stamp - self.offset - arrival
    }

    /// Phone time in units → µs.
    fn to_us(self, units: i64) -> i64 {
        units * 1_000_000 / self.units_per_s
    }

    /// What a stream whose first RTP time is `ts` needs added to its times to
    /// stand on this timeline: nothing when they fit it within
    /// [`OWN_OFFSET_US`] (one clock stamped both) or when it holds no stamp yet,
    /// else what lays that first one on its arrival.
    pub fn shift_for(&self, units: i64, ts: u32, arrival: i64) -> u32 {
        let Some((newest, _)) = self.newest else {
            return 0;
        };
        let stamp = self.to_us(nearest(newest, i64::from(ts) * units)) + self.offset;
        if (stamp - arrival).abs() <= OWN_OFFSET_US {
            return 0;
        }
        let ticks = (arrival - self.offset) * (self.units_per_s / units) / 1_000_000;
        (ticks as u32).wrapping_sub(ts)
    }

    /// The stamp of an RTP time `ts` whose tick is `units` units long
    /// ([`VIDEO_UNITS`] / [`AUDIO_UNITS`]), arrived at `arrival` µs.
    pub fn stamp(&mut self, units: i64, ts: u32, arrival: i64) -> (i64, Laid) {
        let raw = i64::from(ts) * units;
        let Some((newest, newest_at)) = self.newest else {
            self.newest = Some((raw, arrival));
            self.offset = arrival - self.to_us(raw);
            return (arrival, Laid::Anchored);
        };
        let phone = nearest(newest, raw);
        let stamp = self.to_us(phone) + self.offset;
        if phone < newest && arrival - newest_at <= RELAY_US {
            return (stamp, Laid::Late);
        }
        self.newest = Some((phone, arrival));
        if (stamp - arrival).abs() > RELAY_US {
            self.offset = arrival - self.to_us(phone);
            return (arrival, Laid::Relaid);
        }
        (stamp, Laid::Kept)
    }
}

/// The phone time ≡ `raw` (mod 2^32 units) nearest the `newest` one.
fn nearest(newest: i64, raw: i64) -> i64 {
    newest + i64::from((raw - newest) as u32 as i32)
}

/// Sound of `rate` stamped `ts_us` follows the frames before it, whose end
/// is `next_us`, but for the stamps' own jitter.
pub(super) fn follows(ts_us: i64, next_us: i64, rate: u32) -> bool {
    (ts_us - next_us).abs() * i64::from(rate) / 1_000_000 < SPLICE_MIN_FRAMES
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
    /// The sound was moved beside the picture ([`Lipsync`]).
    pub sound_moves: u64,
}

/// See the module doc.
pub struct Feed {
    kind: FeedKind,
    shared: Arc<ShareShared>,
    generation: Option<u64>,
    last_packet_us: i64,
    /// While set, the phone is connected: silence ends nothing.
    held: Arc<AtomicBool>,
    refused_at: Option<i64>,
    depay: H264Depay,
    timeline: SessionTimeline,
    /// The next sound frame's stamp, µs.
    audio_next: Option<i64>,
    /// The sound's next push joins discontinuously (a drop, a lost piece, a
    /// jump, a re-lay, a new stream): it is a splice.
    audio_dropped: bool,
    /// Each stream's SSRC: a new one is a new stream on its own clock.
    video_ssrc: Option<u32>,
    audio_ssrc: Option<u32>,
    /// What each stream's RTP times get added ([`SessionTimeline::shift_for`]).
    video_shift: u32,
    audio_shift: u32,
    /// Finds sound the phone lost without saying so.
    lipsync: Lipsync,
    events: Events,
    samples: Vec<f32>,
    /// What this cast measured of itself, for the log.
    tally: CastTally,
    pub counts: FeedCounts,
}

impl Feed {
    pub fn new(shared: Arc<ShareShared>, kind: FeedKind) -> Self {
        Self {
            kind,
            shared,
            generation: None,
            last_packet_us: 0,
            held: Arc::default(),
            refused_at: None,
            depay: H264Depay::default(),
            timeline: SessionTimeline::new(kind.units_per_s),
            audio_next: None,
            audio_dropped: false,
            video_ssrc: None,
            audio_ssrc: None,
            video_shift: 0,
            audio_shift: 0,
            lipsync: Lipsync::default(),
            events: Events::default(),
            samples: Vec::new(),
            tally: CastTally::default(),
            counts: FeedCounts::default(),
        }
    }

    /// Silence ends no session while `held` is set (the phone's connection is
    /// known to stand).
    pub fn hold_while(&mut self, held: Arc<AtomicBool>) {
        self.held = held;
    }

    pub fn generation(&self) -> Option<u64> {
        self.generation
    }

    pub fn depay_counts(&self) -> super::h264_depay::DepayCounts {
        self.depay.counts
    }

    fn losses(&self) -> Losses {
        Losses {
            filled_frames: self.counts.filled_frames,
            stale_frames: self.counts.stale_frames,
            video_lost_packets: self.depay.counts.lost,
            relays: self.counts.relays,
        }
    }

    /// The session, claimed now if there is none.
    fn session(&mut self, now_us: i64) -> Option<u64> {
        if let Some(g) = self.generation {
            if self.shared.session().is_some_and(|s| s.generation == g) {
                return Some(g);
            }
            // Ended from outside (a stop): start afresh.
            self.tally.end(now_us, self.losses());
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
            name: self.kind.name.to_string(),
            video: VideoHello {
                codec: "avc1".to_string(),
                width: 0,
                height: 0,
            },
            audio: Some(AudioHello {
                rate: self.kind.audio_rate,
                channels: AUDIO_CHANNELS as u32,
            }),
        };
        match self.shared.claim_on(&hello, SharePath::Lan) {
            Ok(g) => {
                info!(
                    generation = g,
                    sharer = self.kind.name,
                    "{}: share session started",
                    self.kind.tag
                );
                self.counts.sessions += 1;
                self.refused_at = None;
                self.generation = Some(g);
                self.depay.new_session();
                self.timeline = SessionTimeline::new(self.kind.units_per_s);
                self.audio_next = None;
                self.audio_dropped = false;
                self.video_ssrc = None;
                self.audio_ssrc = None;
                self.video_shift = 0;
                self.audio_shift = 0;
                self.lipsync = Lipsync::default();
                self.tally = CastTally::start(self.kind.tag, now_us, self.losses());
                Some(g)
            }
            Err(on) => {
                if self.refused_at.is_none() {
                    warn!(sharing = %on, "{}: refused — another sharer is on the share", self.kind.tag);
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
            // the depacketizer restarts on it; the timeline stays
            self.counts.new_streams += 1;
        }
        let units = self.kind.video_units();
        if self.video_ssrc.is_none() && !self.kind.one_clock {
            self.video_shift = self.timeline.shift_for(units, p.timestamp, now_us);
        }
        self.video_ssrc = Some(p.ssrc);
        self.depay.push(&p, &mut self.events);
        let ts = p.timestamp.wrapping_add(self.video_shift);
        let (ts_us, laid) = self.timeline.stamp(units, ts, now_us);
        self.lipsync.video(self.timeline.ahead(ts_us, now_us));
        self.note(laid, false, now_us);
        self.tally.video(ts_us, now_us);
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
        let mut pcm = std::mem::take(&mut self.samples);
        pcm.clear();
        pcm.extend(
            p.payload
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| f32::from(i16::from_be_bytes(*b)) / 32_768.0),
        );
        self.on_pcm(p.ssrc, p.timestamp, &pcm, now_us);
        self.samples = pcm;
    }

    /// One packet's decoded sound (stereo `f32` at the kind's rate).
    pub fn on_pcm(&mut self, ssrc: u32, timestamp: u32, pcm: &[f32], now_us: i64) {
        self.counts.audio_packets += 1;
        self.last_packet_us = now_us;
        let Some(g) = self.session(now_us) else {
            return;
        };
        if self.audio_ssrc.is_some_and(|s| s != ssrc) {
            self.counts.new_streams += 1;
            self.audio_next = None;
            self.audio_dropped = true;
        }
        let units = self.kind.audio_units();
        if self.audio_ssrc.is_none() && !self.kind.one_clock {
            self.audio_shift = self.timeline.shift_for(units, timestamp, now_us);
        }
        self.audio_ssrc = Some(ssrc);
        let ts = timestamp.wrapping_add(self.audio_shift);
        let (ts_us, laid) = self.timeline.stamp(units, ts, now_us);
        self.keep_beside(ts_us, now_us);
        self.note(laid, true, now_us);
        self.tally.audio(ts_us, now_us);
        let frames = (pcm.len() / AUDIO_CHANNELS) as i64;
        let rate = i64::from(self.kind.audio_rate);
        let frame_us = |n: i64| n * 1_000_000 / rate;
        let joined = self
            .audio_next
            .is_some_and(|next| follows(ts_us, next, self.kind.audio_rate));
        self.tally.sound(ts_us, frames, rate, joined);
        let Some(next_us) = self.audio_next else {
            let next = ts_us + frame_us(frames);
            return self.push_pcm(g, ts_us, pcm, next);
        };
        let ahead = ts_us - next_us;
        if !(-MAX_FILL_US..=MAX_FILL_US).contains(&ahead) {
            // a hole or an overlap too long to fill or drop: neither, and no
            // timeline moves
            warn!(
                jump_ms = ahead / 1000,
                "{}: a sound hole over 1 s — not filled", self.kind.tag
            );
            self.audio_dropped = true;
            let next = ts_us + frame_us(frames);
            return self.push_pcm(g, ts_us, pcm, next);
        }
        let hole = ahead * rate / 1_000_000;
        let own_end = ts_us + frame_us(frames);
        let (at, skip, next) = if hole.abs() < JITTER_FRAMES {
            // the stamps' own jitter: the sound runs on continuous, and the
            // next stamp is the packet's own end, so a steady rate
            // difference between the phone's sound clock and its NTP time
            // never adds up; a lost piece of a packet joins at a splice
            if hole >= SPLICE_MIN_FRAMES {
                self.audio_dropped = true;
            }
            (next_us, 0, own_end)
        } else {
            // a hole (> 0) is filled, an overlap (< 0) dropped; |hole| ≥
            // JITTER_FRAMES here, so exactly one of the two is non-zero
            let fill = hole.max(0);
            if fill != 0 {
                self.shared.push_silence(g, next_us, fill as u32);
                self.counts.filled_frames += fill as u64;
            } else {
                // an overlap: what is left of the packet joins at a splice
                self.audio_dropped = true;
            }
            let skip = (-hole).clamp(0, frames);
            self.counts.stale_frames += skip as u64;
            // the next frame's stamp never moves back: an overlap is
            // dropped until the stamps are new again
            (ts_us, skip, own_end.max(next_us))
        };
        let rest = &pcm[skip as usize * AUDIO_CHANNELS..];
        self.push_pcm(g, at + frame_us(skip), rest, next);
    }

    /// Move the later sound stamps when they fell behind the picture's
    /// ([`Lipsync`]); the hole this makes is filled like any other.
    fn keep_beside(&mut self, ts_us: i64, now_us: i64) {
        if self.kind.one_clock {
            return;
        }
        let ahead = self.timeline.ahead(ts_us, now_us);
        let Some(move_us) = self.lipsync.audio(ahead, now_us) else {
            return;
        };
        warn!(
            moved_ms = move_us / 1000,
            "{}: the phone lost sound without a hole in its stamps — moved beside the picture",
            self.kind.tag
        );
        self.counts.sound_moves += 1;
        let ticks = move_us * i64::from(self.kind.audio_rate) / 1_000_000;
        self.audio_shift = self.audio_shift.wrapping_add(ticks as u32);
    }

    /// What a stamp did: a re-lay is counted and forgets the next sound
    /// frame's stamp (no fill or drop across the move).
    fn note(&mut self, laid: Laid, sound: bool, now_us: i64) {
        if laid != Laid::Relaid {
            return;
        }
        warn!(
            sound,
            "{}: a stamp over 1 s off its arrival — the session's offset is laid afresh (both streams)",
            self.kind.tag
        );
        self.counts.relays += 1;
        self.tally.relaid(now_us, self.losses());
        self.audio_next = None;
        self.audio_dropped = true;
    }

    /// Push `pcm`'s frames from `at_us` (none left when an overlap took
    /// the whole packet); the next frame's stamp is `next`.
    fn push_pcm(&mut self, g: u64, at_us: i64, pcm: &[f32], next: i64) {
        self.audio_next = Some(next);
        if pcm.is_empty() {
            return;
        }
        if std::mem::take(&mut self.audio_dropped) {
            self.shared.splice_audio(g);
        }
        self.shared.push_audio(g, at_us, pcm);
    }

    /// The phone gave a sign of life that is no picture and no sound.
    pub fn alive(&mut self, now_us: i64) {
        self.last_packet_us = now_us;
    }

    /// Start the session before its first packet: `false` while another
    /// sharer is on the share.
    pub fn begin(&mut self, now_us: i64) -> bool {
        self.last_packet_us = now_us;
        self.session(now_us).is_some()
    }

    /// The cast is over.
    pub fn end(&mut self, now_us: i64) {
        if let Some(g) = self.generation.take() {
            info!(generation = g, "{}: share session ended", self.kind.tag);
            self.tally.end(now_us, self.losses());
            self.shared.release(g);
        }
    }

    /// Called at least every 100 ms: an idle session ends.
    pub fn tick(&mut self, now_us: i64) {
        if self.generation.is_none() {
            return;
        }
        self.tally.tick(now_us, self.losses());
        if self.held.load(Ordering::Relaxed) {
            return;
        }
        if now_us - self.last_packet_us >= self.kind.idle_end_us {
            info!(
                quiet_s = self.kind.idle_end_us / 1_000_000,
                "{}: nothing came for too long", self.kind.tag
            );
            self.end(now_us);
        }
    }
}

#[cfg(test)]
#[path = "feed_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "feed_scenario_tests.rs"]
mod scenario_tests;
