//! #364: the loopback receiver over real UDP sockets.

use std::net::UdpSocket;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use super::*;
use crate::screen_share::ShareShared;
use crate::screen_share::phone::kind::AIRPLAY;

fn rtp(seq: u16, ts: u32, payload: &[u8]) -> Vec<u8> {
    let mut d = vec![0x80, 0x80 | 96];
    d.extend_from_slice(&seq.to_be_bytes());
    d.extend_from_slice(&ts.to_be_bytes());
    d.extend_from_slice(&1u32.to_be_bytes());
    d.extend_from_slice(payload);
    d
}

#[test]
fn a_video_datagram_on_loopback_starts_the_share_and_stop_ends_the_thread() {
    let shared = Arc::new(ShareShared::default());
    let feed = Arc::new(Mutex::new(Feed::new(shared.clone(), AIRPLAY)));
    let state = Arc::new(ReceiverState::default());
    let socket = bind(0).unwrap();
    let addr = socket.local_addr().unwrap();
    let (f, s) = (feed.clone(), state.clone());
    let t = std::thread::spawn(move || run(&socket, Stream::Video, &f, &s, &|| 1_000));
    let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
    tx.send_to(&rtp(1, 0, &[0x65, 0x88, 0x84]), addr).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    // wait for the unit itself, not only the session: the thread claims the
    // session before it queues the unit (a race on Windows, CI run 49835285560)
    while (shared.session().is_none() || shared.video().received() < 1)
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(shared.session().is_some());
    assert_eq!(shared.video().received(), 1);
    state.stop.store(true, Ordering::Relaxed);
    t.join().unwrap();
}

#[test]
fn the_socket_is_loopback_only() {
    let s = bind(0).unwrap();
    assert!(s.local_addr().unwrap().ip().is_loopback());
}

#[test]
fn the_ports_are_the_ones_uxplay_is_started_with() {
    assert_eq!(Stream::Video.port(), 5600);
    assert_eq!(Stream::Audio.port(), 5602);
}

#[test]
fn only_the_wake_and_an_icmp_report_leave_the_socket_usable() {
    use std::io::ErrorKind;
    assert!(goes_on_after(ErrorKind::WouldBlock));
    assert!(goes_on_after(ErrorKind::TimedOut));
    assert!(goes_on_after(ErrorKind::ConnectionReset));
    assert!(!goes_on_after(ErrorKind::ConnectionRefused));
    assert!(!goes_on_after(ErrorKind::PermissionDenied));
    assert!(!goes_on_after(ErrorKind::Other));
}

#[test]
fn the_receiver_goes_on_through_its_idle_wakes() {
    let shared = Arc::new(ShareShared::default());
    let feed = Arc::new(Mutex::new(Feed::new(shared.clone(), AIRPLAY)));
    let state = Arc::new(ReceiverState::default());
    let socket = bind(0).unwrap();
    let addr = socket.local_addr().unwrap();
    let (f, s) = (feed.clone(), state.clone());
    let t = std::thread::spawn(move || run(&socket, Stream::Video, &f, &s, &|| 1_000));
    // a few 100 ms wakes with nothing received
    std::thread::sleep(std::time::Duration::from_millis(350));
    assert!(!t.is_finished(), "an idle wake never ends the receiver");
    let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
    // A sender goes on sending, as UxPlay does: one datagram that meets a wake
    // may be lost (Winsock's SO_RCVTIMEO: "indeterminate" after a timeout; one
    // never came in 5 s on CI run 51632719192).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut seq = 0;
    while shared.session().is_none() && std::time::Instant::now() < deadline {
        seq += 1;
        tx.send_to(&rtp(seq, 0, &[0x65, 0x88, 0x84]), addr).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!t.is_finished(), "the receiver still runs");
    assert!(shared.session().is_some());
    state.stop.store(true, Ordering::Relaxed);
    t.join().unwrap();
}

#[test]
fn the_receive_buffer_asked_for_is_4_mib() {
    assert_eq!(RECV_BUFFER, 4 << 20);
}
