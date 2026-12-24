//! #415: a VBAN stream as the sound of an NDI item (`ndi_item`). One thread a
//! port reads the packets into the `Feed` of each item that names the port;
//! the page producer's sound stage takes the sender's clock from there. The
//! other direction is `vban_out`, the packet's layout is described in
//! `vban_packet`.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sp_core::ndi_item::VbanSound;
use tracing::{info, warn};

use crate::playback::ndi_item::LiveNdi;
use crate::playback::vban_packet::{
    VBAN_CHANNELS, VBAN_FORMAT_SR_48K_AUDIO, VBAN_HEADER_LEN, VBAN_MAGIC, VBAN_SAMPLE_RATE_HZ,
    VBAN_STREAM_NAME_LEN,
};

/// So long a read waits; then the thread looks who is there.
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

/// So long without a packet and the sound does not come.
const QUIET: Duration = Duration::from_secs(2);

/// The sound of an item's stream, as it comes.
#[derive(Default)]
pub struct Coming {
    /// Who sends it, and when last. Two senders of one name would be heard as
    /// pieces of both.
    from: Option<(Ipv4Addr, Instant)>,
    frames: i64,
    told: bool,
}

impl Coming {
    /// The sound of `packet` and when it begins (100 ns), when it is `vban`'s.
    pub fn take(
        &mut self,
        vban: &VbanSound,
        packet: &[u8],
        sender: Ipv4Addr,
        now: Instant,
    ) -> Option<(i64, Vec<f32>)> {
        let named = vban.from.is_empty() || vban.from.parse() == Ok(sender);
        let another = self.from.is_some_and(|(from, _)| from != sender) && !self.is_quiet(now);
        if !named || another {
            return None;
        }
        match read(packet, &vban.stream) {
            Read::Other => None,
            Read::Unreadable => {
                once(&mut self.told, || {
                    let format = &packet[4..8];
                    warn!(?vban, ?format, "vban in: only 48 kHz PCM is read - silent");
                });
                None
            }
            Read::Sound(samples) => {
                self.from = Some((sender, now));
                let at_100ns = self.frames * 10_000_000 / VBAN_SAMPLE_RATE_HZ;
                self.frames += (samples.len() / VBAN_CHANNELS) as i64;
                Some((at_100ns, samples))
            }
        }
    }

    pub fn is_quiet(&self, now: Instant) -> bool {
        let last = self.from.map(|(_, at)| at);
        last.is_none_or(|at| now.saturating_duration_since(at) > QUIET)
    }
}

/// Who listens on which port, and the ports that have their thread. A port
/// has one socket for all its items: one that is paused, or that ends as the
/// next one begins, takes the sound from no other.
#[derive(Default)]
struct Ports {
    items: Vec<(u16, Arc<LiveNdi>)>,
    open: BTreeSet<u16>,
}

static PORTS: Mutex<Ports> = Mutex::new(Ports {
    items: Vec::new(),
    open: BTreeSet::new(),
});

fn ports() -> MutexGuard<'static, Ports> {
    PORTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One live item's place on the port it names; free when this is dropped.
pub struct VbanIn {
    live: Arc<LiveNdi>,
    port: Option<u16>,
}

impl VbanIn {
    pub fn new(live: Arc<LiveNdi>) -> Self {
        Self { live, port: None }
    }

    /// Listen where the item's settings say now.
    pub fn follow(&mut self) {
        self.listen_on(self.live.settings().vban.map(|vban| vban.port));
    }

    fn listen_on(&mut self, port: Option<u16>) {
        if self.port == port {
            return;
        }
        let mut ports = ports();
        let mine = |(_, live): &(u16, Arc<LiveNdi>)| Arc::ptr_eq(live, &self.live);
        ports.items.retain(|item| !mine(item));
        self.port = port;
        let Some(port) = port else {
            return;
        };
        ports.items.push((port, self.live.clone()));
        if ports.open.insert(port) {
            let thread = std::thread::Builder::new().name(format!("vban-in-{port}"));
            if let Err(e) = thread.spawn(move || listen(port)) {
                ports.open.remove(&port);
                warn!(%e, port, "vban in: no thread - the item stays silent");
            }
        }
    }
}

impl Drop for VbanIn {
    fn drop(&mut self) {
        self.listen_on(None);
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

/// The thread of `port`: it ends with the last item there.
fn listen(port: u16) {
    let mut socket = None;
    let mut told = false;
    // The longest there is: Windows fails a read that is too short.
    let mut packet = vec![0u8; 65_535];
    loop {
        let items: Vec<_> = {
            let mut ports = ports();
            let here = ports.items.iter().filter(|(on, _)| *on == port);
            let items: Vec<_> = here.map(|(_, live)| live.clone()).collect();
            if items.is_empty() {
                // Free before the next thread of the port may begin.
                drop(socket.take());
                ports.open.remove(&port);
                return;
            }
            items
        };
        let Some(open) = &socket else {
            match open(port) {
                Ok(new) => {
                    info!(port, "vban in: listening");
                    socket = Some(new);
                }
                Err(e) => {
                    once(&mut told, || {
                        warn!(%e, port, "vban in: the port is not free - trying again");
                    });
                    std::thread::sleep(RETRY);
                }
            }
            continue;
        };
        match open.recv_from(&mut packet) {
            Ok((len, SocketAddr::V4(sender))) => {
                for live in items {
                    live.packet(port, &packet[..len], *sender.ip(), Instant::now());
                }
            }
            Ok(_) => {}
            Err(e) => nothing(&e),
        }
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

#[cfg(test)]
#[path = "vban_in_tests.rs"]
mod tests;
