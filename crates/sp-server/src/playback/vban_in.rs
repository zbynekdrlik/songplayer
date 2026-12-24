//! #415: a VBAN stream as the sound of an NDI item (`ndi_item`). A thread of
//! its own reads the packets into the item's `Feed`; the page producer's sound
//! stage takes the sender's clock from there. The other direction is
//! `vban_out`, the packet's layout is described in `vban_packet`.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sp_core::ndi_item::VbanSound;
use tracing::{info, warn};

use crate::playback::ndi_item::LiveNdi;
use crate::playback::vban_packet::{
    VBAN_CHANNELS, VBAN_FORMAT_SR_48K_AUDIO, VBAN_HEADER_LEN, VBAN_MAGIC, VBAN_SAMPLE_RATE_HZ,
    VBAN_STREAM_NAME_LEN,
};

/// So long a read waits; then the thread looks at the settings again.
const LOOK: Duration = Duration::from_millis(100);
/// A port that could not be opened is tried again after this.
const RETRY: Duration = Duration::from_millis(500);

/// What a packet is to one stream's listener.
#[derive(Debug, PartialEq)]
pub enum Read {
    /// No sound of this stream.
    Other,
    /// This stream, in a format that is not read.
    Unreadable,
    /// Its sound, interleaved stereo at 48 kHz.
    Sound(Vec<f32>),
}

/// The bytes of one sample and its value, by `format_bit`.
type Sample = (usize, fn(&[u8]) -> f32);

fn sample(format_bit: u8) -> Option<Sample> {
    Some(match format_bit {
        1 => (2, |b| {
            f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0
        }),
        2 => (3, |b| {
            i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2_147_483_648.0
        }),
        3 => (4, |b| {
            i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0
        }),
        4 => (4, |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        _ => return None,
    })
}

/// `packet` to the listener of `stream`. One channel goes to both sides, of
/// more the first two are taken.
pub fn read(packet: &[u8], stream: &str) -> Read {
    let Some((header, data)) = packet.split_at_checked(VBAN_HEADER_LEN) else {
        return Read::Other;
    };
    let name = &header[8..8 + VBAN_STREAM_NAME_LEN];
    let name = name.split(|b| *b == 0).next().unwrap_or_default();
    // The top three bits: sound, not a serial line, text or a service.
    let is_sound = header[4] >> 5 == 0;
    if header[..4] != VBAN_MAGIC || !is_sound || name != stream.as_bytes() {
        return Read::Other;
    }
    let (frames, channels) = (usize::from(header[5]) + 1, usize::from(header[6]) + 1);
    let Some((bytes, value)) = sample(header[7]) else {
        return Read::Unreadable;
    };
    let line = channels * bytes;
    if header[4] != VBAN_FORMAT_SR_48K_AUDIO || data.len() < frames * line {
        return Read::Unreadable;
    }
    let right = if channels == 1 { 0 } else { bytes };
    let of = |line: &[u8]| [value(line), value(&line[right..])];
    let sound = data.chunks_exact(line).take(frames).flat_map(of);
    // A float sender may send anything.
    Read::Sound(sound.map(|s| if s.is_finite() { s } else { 0.0 }).collect())
}

/// The listener of one live item; it ends when this is dropped.
pub struct VbanIn {
    stop: Arc<AtomicBool>,
}

impl VbanIn {
    pub fn start(live: Arc<LiveNdi>) -> Self {
        let stop = Arc::<AtomicBool>::default();
        let stopped = stop.clone();
        let thread = std::thread::Builder::new().name("vban-in".to_string());
        if let Err(e) = thread.spawn(move || listen(&live, &stopped)) {
            warn!(%e, "vban in: no thread - the item stays silent");
        }
        Self { stop }
    }
}

impl Drop for VbanIn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn open(port: u16) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))?;
    socket.set_read_timeout(Some(LOOK))?;
    Ok(socket)
}

/// `log`, the first time only.
#[cfg_attr(test, mutants::skip)] // a log line only
fn once(told: &mut bool, log: impl FnOnce()) {
    if !std::mem::replace(told, true) {
        log();
    }
}

/// No packet: none came in time, or the socket failed.
#[cfg_attr(test, mutants::skip)] // a socket that fails cannot be made here
fn nothing(e: &std::io::Error) {
    if ![ErrorKind::WouldBlock, ErrorKind::TimedOut].contains(&e.kind()) {
        warn!(%e, "vban in: a read failed");
        std::thread::sleep(LOOK);
    }
}

/// The thread's body: whatever stream the item names now.
fn listen(live: &LiveNdi, stop: &AtomicBool) {
    let mut told = false;
    while !stop.load(Ordering::Relaxed) {
        let Some(vban) = live.settings().vban else {
            std::thread::sleep(LOOK);
            continue;
        };
        match open(vban.port) {
            Ok(socket) => {
                told = false;
                info!(?vban, "vban in: listening");
                hear(&socket, &vban, live, stop);
            }
            Err(e) => {
                // The item before this one may hold it for a moment.
                once(&mut told, || {
                    warn!(%e, port = vban.port, "vban in: the port is not free - trying again");
                });
                std::thread::sleep(RETRY);
            }
        }
    }
}

/// Take `vban`'s sound from `socket` until the item names another one.
fn hear(socket: &UdpSocket, vban: &VbanSound, live: &LiveNdi, stop: &AtomicBool) {
    let from: Option<Ipv4Addr> = vban.from.parse().ok();
    let mut packet = [0u8; 2_048];
    let (mut frames, mut told) = (0i64, false);
    while !stop.load(Ordering::Relaxed) && live.settings().vban.as_ref() == Some(vban) {
        let (len, sender) = match socket.recv_from(&mut packet) {
            Ok((len, SocketAddr::V4(sender))) => (len, *sender.ip()),
            Ok(_) => continue,
            Err(e) => {
                nothing(&e);
                continue;
            }
        };
        if from.is_some_and(|from| from != sender) {
            continue;
        }
        match read(&packet[..len], &vban.stream) {
            Read::Other => {}
            Read::Unreadable => {
                once(&mut told, || {
                    let format = &packet[4..8];
                    warn!(?vban, ?format, "vban in: only 48 kHz PCM is read - silent");
                });
            }
            Read::Sound(samples) => {
                let at_100ns = frames * 10_000_000 / VBAN_SAMPLE_RATE_HZ;
                frames += (samples.len() / VBAN_CHANNELS) as i64;
                live.heard(at_100ns, samples, Instant::now());
            }
        }
    }
}

#[cfg(test)]
#[path = "vban_in_tests.rs"]
mod tests;
