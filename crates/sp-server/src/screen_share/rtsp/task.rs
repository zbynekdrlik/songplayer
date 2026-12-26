//! Lets Android phones in: once a second it reads the phones' switch and PIN
//! (AirPlay's, `airplay::task::read_stored`) and the LAN address, keeps one listener
//! on that address alone (never on the Dante network), and publishes
//! `share.rtsp`.

use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sp_core::screen_share_rtsp::{RTSP_PORT, RtspStatus, address};
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use tracing::{debug, info, warn};

use super::conn::{Counts, Phones, serve};
use crate::screen_share::ShareShared;
use crate::screen_share::airplay::child::Wanted;
use crate::screen_share::airplay::task::read_stored;

/// Connections at once: one phone casts, one more may be asking.
pub const MAX_PHONES: usize = 4;
const WAKE: Duration = Duration::from_millis(100);

/// Where and with which PIN phones are let in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Door {
    pub ip: Ipv4Addr,
    pub pin: String,
}

/// The door the settings and the network ask for now.
pub fn wanted_door(wanted: &Wanted, lan: Option<Ipv4Addr>) -> Option<Door> {
    if !wanted.enabled || wanted.pin.is_empty() {
        return None;
    }
    Some(Door {
        ip: lan?,
        pin: wanted.pin.clone(),
    })
}

/// The connections open now; one's place is free again when it is dropped.
struct Seat(Arc<AtomicUsize>);

impl Seat {
    fn take(open: &Arc<AtomicUsize>) -> Option<Seat> {
        let seat = Seat(open.clone());
        (open.fetch_add(1, Ordering::SeqCst) < MAX_PHONES).then_some(seat)
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Accept phones on `listener` until `phones.stop`.
pub fn accept(
    listener: TcpListener,
    shared: Arc<ShareShared>,
    phones: Arc<Phones>,
    pin: String,
    now_us: fn() -> i64,
) {
    let open = Arc::new(AtomicUsize::new(0));
    while !phones.stop.load(Ordering::Relaxed) {
        let Ok((stream, from)) = listener.accept() else {
            // nobody (the listener does not block), or one that already left
            std::thread::sleep(WAKE);
            continue;
        };
        let Some(seat) = Seat::take(&open) else {
            debug!(%from, "rtsp: too many phones at once, one is turned away");
            continue;
        };
        debug!(%from, "rtsp: a phone connected");
        let (shared, phones, pin) = (shared.clone(), phones.clone(), pin.clone());
        let started = std::thread::Builder::new()
            .name("rtsp-phone".into())
            .spawn(move || {
                let _seat = seat;
                // an accepted socket may inherit the listener's not blocking
                let served = stream
                    .set_nonblocking(false)
                    .map_err(|e| e.to_string())
                    .and_then(|()| serve(stream, shared, phones, pin, &now_us));
                if let Err(e) = served {
                    warn!(%e, "rtsp: a phone could not be served");
                }
            });
        if let Err(e) = started {
            warn!(%e, "rtsp: no thread for a phone");
        }
    }
}

/// Listen on `at`; the thread ends with `phones.stop`.
pub fn listen(
    at: SocketAddr,
    shared: Arc<ShareShared>,
    phones: Arc<Phones>,
    pin: String,
    now_us: fn() -> i64,
) -> std::io::Result<SocketAddr> {
    let listener = TcpListener::bind(at)?;
    listener.set_nonblocking(true)?;
    let at = listener.local_addr()?;
    std::thread::Builder::new()
        .name("rtsp-listen".into())
        .spawn(move || accept(listener, shared, phones, pin, now_us))?;
    Ok(at)
}

/// `share.rtsp` from its parts.
pub fn status_of(
    enabled: bool,
    door: Option<&Door>,
    error: Option<&str>,
    c: &Counts,
) -> RtspStatus {
    RtspStatus {
        enabled,
        address: door.map(|d| address(&d.ip.to_string(), &d.pin)),
        reason: error.map(str::to_string),
        connections: c.connections,
        wrong_pins: c.wrong_pins,
        video_packets: c.cast.video_packets,
        audio_packets: c.cast.audio_packets,
        bad_packets: c.cast.bad_packets + c.bad_sound,
        units: c.cast.units,
        broken_units: c.cast.broken_units,
        filled_frames: c.cast.filled_frames,
        stale_frames: c.cast.stale_frames,
        relays: c.cast.relays,
        sound_moves: c.cast.sound_moves,
    }
}

/// The task (module doc).
#[cfg_attr(test, mutants::skip)] // the glue of the clock, the network and the settings
pub fn spawn(pool: SqlitePool, shared: Arc<ShareShared>, mut shutdown: broadcast::Receiver<()>) {
    tokio::spawn(async move {
        let mut open: Option<(Door, Arc<Phones>)> = None;
        let mut counts = Counts::default();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut lan = None;
        let mut wanted = Wanted {
            enabled: false,
            name: String::new(),
            pin: String::new(),
        };
        let mut error: Option<String> = None;
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                _ = shutdown.recv() => break,
            }
            // a read that failed changes nothing: a cast is never cut for it
            match read_stored(&pool).await {
                Ok(w) => wanted = w,
                Err(e) => warn!(%e, "rtsp: the settings could not be read, the last ones stand"),
            }
            lan = crate::mdns::lan_ipv4_or(lan).await;
            let door = wanted_door(&wanted, lan);
            let old = error.take();
            if wanted.enabled && lan.is_none() {
                error = Some("this PC has no LAN address".to_string());
            }
            if open.as_ref().map(|(d, _)| d) != door.as_ref() {
                if let Some((_, phones)) = open.take() {
                    // the new door opens a second later: the old listener
                    // holds the port until it saw this
                    phones.stop.store(true, Ordering::Relaxed);
                    info!("rtsp: phones are let in no more");
                } else if let Some(door) = &door {
                    let phones = Arc::new(Phones {
                        counts: Mutex::new(counts),
                        ..Phones::default()
                    });
                    let at = SocketAddr::from((door.ip, RTSP_PORT));
                    match listen(at, shared.clone(), phones.clone(), door.pin.clone(), now_us) {
                        Ok(at) => {
                            info!(%at, "rtsp: phones are let in");
                            open = Some((door.clone(), phones));
                        }
                        Err(e) => {
                            error = Some(format!("port {RTSP_PORT} could not be opened: {e}"))
                        }
                    }
                }
            }
            if let Some(e) = error.as_ref().filter(|e| old.as_ref() != Some(*e)) {
                warn!(%e, "rtsp: phones cannot be let in");
            }
            if let Some((_, phones)) = &open {
                counts = *phones.counts.lock().unwrap_or_else(|p| p.into_inner());
            }
            let on = open.as_ref().map(|(d, _)| d);
            shared.set_rtsp(status_of(wanted.enabled, on, error.as_deref(), &counts));
        }
        if let Some((_, phones)) = open {
            phones.stop.store(true, Ordering::Relaxed);
        }
    });
}

#[cfg_attr(test, mutants::skip)]
fn now_us() -> i64 {
    crate::playback::fleet_shift::timeline_now_100ns() / 10
}

#[cfg(test)]
#[path = "task_tests.rs"]
mod tests;
