//! One phone's TCP connection, on its own thread: RTSP requests and, between
//! them, `$`-framed packets (RFC 2326 §10.12) into the phone's [`Feed`].
//!
//! It ends with the connection, the phone's goodbye, a wrong PIN, bytes that
//! are neither, no right PIN in [`LOGIN_US`], or [`FeedKind::idle_end_us`](crate::screen_share::phone::kind::FeedKind)
//! without one: a phone that walked out of the Wi-Fi never says so.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rtsp_types::{Message, ParseError};
use tracing::{debug, info, warn};

use super::dialogue::{Dialogue, PinGuards, Then};
use super::sound::Sound;
use crate::screen_share::ShareShared;
use crate::screen_share::phone::feed::{Feed, FeedCounts};
use crate::screen_share::phone::h264_depay::DepayCounts;
use crate::screen_share::phone::kind::RTSP;
use crate::screen_share::phone::rtp;

/// The longest request, its description included.
pub const MAX_REQUEST_BYTES: usize = 65_536;
/// A `$` frame's own bytes: the mark, the channel, the length.
const FRAME_HEAD: usize = 4;
/// A connection without the PIN is closed after this long, µs.
pub const LOGIN_US: i64 = 10_000_000;
/// The most bytes it may have waiting until then.
pub const MAX_LOGIN_BYTES: usize = 8_192;
const WAKE: Duration = Duration::from_millis(100);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// What all the connections share.
#[derive(Default)]
pub struct Phones {
    pub stop: AtomicBool,
    pub guards: Mutex<PinGuards>,
    pub counts: Mutex<Counts>,
}

/// What the connections counted, over all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub connections: u64,
    pub wrong_pins: u64,
    /// Sound packets that were no Opus.
    pub bad_sound: u64,
    pub cast: CastCounts,
}

/// The streams' numbers that `share.rtsp` shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CastCounts {
    pub video_packets: u64,
    pub audio_packets: u64,
    pub bad_packets: u64,
    pub filled_frames: u64,
    pub stale_frames: u64,
    pub relays: u64,
    pub sound_moves: u64,
    pub units: u64,
    pub broken_units: u64,
}

impl CastCounts {
    fn of(f: &FeedCounts, d: &DepayCounts) -> Self {
        Self {
            video_packets: f.video_packets,
            audio_packets: f.audio_packets,
            bad_packets: f.bad_packets,
            filled_frames: f.filled_frames,
            stale_frames: f.stale_frames,
            relays: f.relays,
            sound_moves: f.sound_moves,
            units: d.units,
            broken_units: d.broken,
        }
    }

    /// Add what one phone counted between `before` and `now`.
    fn add(&mut self, now: &Self, before: &Self) {
        self.video_packets += now.video_packets - before.video_packets;
        self.audio_packets += now.audio_packets - before.audio_packets;
        self.bad_packets += now.bad_packets - before.bad_packets;
        self.filled_frames += now.filled_frames - before.filled_frames;
        self.stale_frames += now.stale_frames - before.stale_frames;
        self.relays += now.relays - before.relays;
        self.sound_moves += now.sound_moves - before.sound_moves;
        self.units += now.units - before.units;
        self.broken_units += now.broken_units - before.broken_units;
    }
}

/// One whole piece at the start of `buf`.
#[derive(Debug, PartialEq, Eq)]
pub enum Piece {
    /// More bytes are needed.
    Part,
    /// A packet on `channel`: `buf[4..end]`.
    Packet { channel: u8, end: usize },
    /// A message: `buf[..end]`.
    Request { end: usize },
    /// Neither, or too long.
    Broken,
}

/// What `buf` starts with. An empty line between two messages is allowed
/// (RFC 2326 §4.1) and comes as a request of its own two bytes.
pub fn piece(buf: &[u8]) -> Piece {
    match buf {
        [b'$', channel, hi, lo, ..] => {
            let end = FRAME_HEAD + usize::from(u16::from_be_bytes([*hi, *lo]));
            if buf.len() < end {
                return Piece::Part;
            }
            Piece::Packet {
                channel: *channel,
                end,
            }
        }
        [b'\r', b'\n', ..] => Piece::Request { end: 2 },
        _ => match Message::<Vec<u8>>::parse(buf) {
            Ok((_, end)) => Piece::Request { end },
            Err(ParseError::Incomplete(_)) if buf.len() < MAX_REQUEST_BYTES => Piece::Part,
            Err(_) => Piece::Broken,
        },
    }
}

/// One phone.
struct Phone {
    from: IpAddr,
    dialogue: Dialogue,
    feed: Feed,
    sound: Sound,
    phones: Arc<Phones>,
    bad_sound: u64,
    /// What of this phone's streams is in the shared counts already.
    published: CastCounts,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Phone {
    /// Take every whole piece off `buf`; the answers go to `out`. `false`:
    /// the connection is over.
    fn take(&mut self, buf: &mut Vec<u8>, out: &mut Vec<u8>, now_us: i64) -> bool {
        let mut at = 0;
        let goes_on = loop {
            match piece(&buf[at..]) {
                Piece::Part => break true,
                Piece::Broken => {
                    warn!("rtsp: neither a request nor a packet — the connection is closed");
                    break false;
                }
                Piece::Packet { channel, end } => {
                    self.packet(channel, &buf[at + FRAME_HEAD..at + end], now_us);
                    at += end;
                }
                Piece::Request { end } => {
                    let goes_on = self.request(&buf[at..at + end], out, now_us);
                    at += end;
                    if !goes_on {
                        break false;
                    }
                }
            }
        };
        buf.drain(..at);
        goes_on
    }

    fn request(&mut self, bytes: &[u8], out: &mut Vec<u8>, now_us: i64) -> bool {
        let Ok((Message::Request(r), _)) = Message::<Vec<u8>>::parse(bytes) else {
            // an empty line, or an answer to nothing we asked
            return true;
        };
        let feed = &mut self.feed;
        let (answer, then) = {
            let mut guards = lock(&self.phones.guards);
            let guard = guards.of(self.from, now_us);
            self.dialogue
                .answer(&r, guard, now_us, || feed.begin(now_us))
        };
        if self.dialogue.admitted() {
            info!(method = ?r.method(), status = ?answer.status(), "rtsp: a phone's request");
        } else if then == Then::Close {
            warn!(from = %self.from, "rtsp: a phone gave a wrong PIN, or gives any while it is locked out");
            lock(&self.phones.counts).wrong_pins += 1;
        }
        answer.write(out).is_ok() && then == Then::GoOn
    }

    fn packet(&mut self, channel: u8, data: &[u8], now_us: i64) {
        let Some(on) = self.dialogue.recording() else {
            return;
        };
        if on.video == Some(channel) {
            self.feed.on_video(data, now_us);
        } else if on.audio == Some(channel) {
            let Ok(p) = rtp::parse(data) else {
                self.bad_sound += 1;
                return;
            };
            match self.sound.decode(p.payload) {
                Some(pcm) => self.feed.on_pcm(p.ssrc, p.timestamp, pcm, now_us),
                None => self.bad_sound += 1,
            }
        }
        // else RTCP: its times are when the phone SENT a stamp, no better
        // than when it came
    }

    fn publish(&mut self) {
        if self.dialogue.recording().is_none() {
            return;
        }
        let mut c = lock(&self.phones.counts);
        c.bad_sound += std::mem::take(&mut self.bad_sound);
        let now = CastCounts::of(&self.feed.counts, &self.feed.depay_counts());
        c.cast.add(&now, &self.published);
        self.published = now;
    }
}

/// Whether a connection without the PIN had its time or its bytes.
fn login_is_over(since_us: i64, waiting: usize) -> bool {
    since_us >= LOGIN_US || waiting > MAX_LOGIN_BYTES
}

/// Serve `stream` until it is over (module doc).
pub fn serve(
    mut stream: TcpStream,
    shared: Arc<ShareShared>,
    phones: Arc<Phones>,
    pin: String,
    now_us: &dyn Fn() -> i64,
) -> Result<(), String> {
    let fail = |e: std::io::Error| e.to_string();
    stream.set_read_timeout(Some(WAKE)).map_err(fail)?;
    stream
        .set_write_timeout(Some(WRITE_TIMEOUT))
        .map_err(fail)?;
    let mut phone = Phone {
        from: stream.peer_addr().map_err(fail)?.ip(),
        dialogue: Dialogue::new(pin, format!("{:08x}", rand::random::<u32>())),
        feed: Feed::new(shared, RTSP),
        sound: Sound::new()?,
        phones: phones.clone(),
        bad_sound: 0,
        published: CastCounts::default(),
    };
    lock(&phones.counts).connections += 1;
    let mut buf = Vec::new();
    let mut out = Vec::new();
    let mut chunk = vec![0u8; 65_536];
    let started_us = now_us();
    let mut heard_us = started_us;
    let ended = loop {
        if phones.stop.load(Ordering::Relaxed) {
            break "SongPlayer lets no phones in any more";
        }
        let got = stream.read(&mut chunk);
        let now = now_us();
        match got {
            Ok(0) => break "the phone closed the connection",
            Ok(n) => {
                heard_us = now;
                phone.feed.alive(now);
                buf.extend_from_slice(&chunk[..n]);
                let goes_on = phone.take(&mut buf, &mut out, now);
                let sent = stream.write_all(&out);
                out.clear();
                if !goes_on {
                    break "the dialogue is over";
                }
                if sent.is_err() {
                    break "an answer could not be sent";
                }
            }
            Err(e) => match e.kind() {
                ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted => {}
                _ => break "the connection broke",
            },
        }
        if !phone.dialogue.admitted() && login_is_over(now - started_us, buf.len()) {
            break "no PIN was given";
        }
        if now - heard_us >= RTSP.idle_end_us {
            break "the phone has been silent too long";
        }
        phone.feed.tick(now);
        phone.publish();
    };
    phone.feed.end(now_us());
    phone.publish();
    if phone.dialogue.admitted() {
        info!(ended, "rtsp: a phone's connection ended");
    } else {
        debug!(ended, "rtsp: a connection ended before its PIN");
    }
    Ok(())
}

#[cfg(test)]
#[path = "conn_tests.rs"]
mod tests;
