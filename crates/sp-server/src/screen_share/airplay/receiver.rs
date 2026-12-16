//! #364: the two loopback UDP sockets UxPlay forwards to — one thread each
//! (`airplay-video`, `airplay-audio`), both feeding the one [`Feed`].
//!
//! Bound to 127.0.0.1 only (UxPlay runs on the same PC); a datagram from any
//! other source is dropped and counted. Each thread wakes at least every
//! 100 ms to end an idle session ([`Feed::tick`]). The receive buffers are
//! raised to 4 MiB: a key picture's burst is hundreds of packets at once.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tracing::{error, info};

use super::feed::Feed;

/// UxPlay's `-vrtp` destination port.
pub const VIDEO_PORT: u16 = 5600;
/// UxPlay's `-artp` destination port.
pub const AUDIO_PORT: u16 = 5602;
/// The socket receive buffer asked for, bytes.
pub const RECV_BUFFER: usize = 4 * 1024 * 1024;
const WAKE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Video,
    Audio,
}

impl Stream {
    pub fn port(self) -> u16 {
        match self {
            Stream::Video => VIDEO_PORT,
            Stream::Audio => AUDIO_PORT,
        }
    }
}

/// What the threads share with the status.
#[derive(Debug, Default)]
pub struct ReceiverState {
    pub stop: AtomicBool,
    pub foreign: AtomicU64,
    pub bound: AtomicU64,
}

/// A loopback UDP socket for `port` (0 = any, for tests) with the large
/// receive buffer.
pub fn bind(port: u16) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_recv_buffer_size(RECV_BUFFER)?;
    s.bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)).into())?;
    let s: UdpSocket = s.into();
    s.set_read_timeout(Some(WAKE))?;
    Ok(s)
}

/// Receive on `socket` until `state.stop`.
pub fn run(
    socket: &UdpSocket,
    stream: Stream,
    feed: &Mutex<Feed>,
    state: &ReceiverState,
    now_us: &dyn Fn() -> i64,
) {
    let mut buf = vec![0u8; 65_536];
    while !state.stop.load(Ordering::Relaxed) {
        let got = socket.recv_from(&mut buf);
        let now = now_us();
        let mut f = feed.lock().unwrap_or_else(|p| p.into_inner());
        match got {
            Ok((n, from)) if from.ip().is_loopback() => match stream {
                Stream::Video => f.on_video(&buf[..n], now),
                Stream::Audio => f.on_audio(&buf[..n], now),
            },
            Ok(_) => {
                state.foreign.fetch_add(1, Ordering::Relaxed);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            // Windows reports an ICMP port-unreachable of an earlier send on
            // a UDP socket as a receive error; nothing is lost by going on.
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
            Err(e) => {
                error!(?stream, %e, "airplay: receiving failed — the receiver stops");
                break;
            }
        }
        f.tick(now);
    }
    info!(?stream, "airplay: receiver stopped");
}

/// Bind both ports and start both threads (production glue: the fixed
/// ports would collide between parallel test processes; `run` and `bind`
/// are tested). A port that cannot be bound is
/// an error (another program holds it): nothing is started.
#[cfg_attr(test, mutants::skip)]
pub fn start(
    feed: Arc<Mutex<Feed>>,
    state: Arc<ReceiverState>,
    now_us: fn() -> i64,
) -> std::io::Result<()> {
    let video = bind(VIDEO_PORT)?;
    let audio = bind(AUDIO_PORT)?;
    for (socket, stream) in [(video, Stream::Video), (audio, Stream::Audio)] {
        let feed = feed.clone();
        let thread_state = state.clone();
        let name = match stream {
            Stream::Video => "airplay-video",
            Stream::Audio => "airplay-audio",
        };
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || run(&socket, stream, &feed, &thread_state, &now_us))?;
        state.bound.fetch_add(1, Ordering::Relaxed);
    }
    info!(
        video = VIDEO_PORT,
        audio = AUDIO_PORT,
        "airplay: receiving UxPlay's RTP on 127.0.0.1"
    );
    Ok(())
}

#[cfg(test)]
#[path = "receiver_tests.rs"]
mod tests;
