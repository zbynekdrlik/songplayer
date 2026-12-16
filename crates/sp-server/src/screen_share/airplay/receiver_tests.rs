//! #364: the loopback receiver over real UDP sockets.

use std::net::UdpSocket;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use super::*;
use crate::screen_share::ShareShared;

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
    let feed = Arc::new(Mutex::new(Feed::new(shared.clone())));
    let state = Arc::new(ReceiverState::default());
    let socket = bind(0).unwrap();
    let addr = socket.local_addr().unwrap();
    let (f, s) = (feed.clone(), state.clone());
    let t = std::thread::spawn(move || run(&socket, Stream::Video, &f, &s, &|| 1_000));
    let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
    tx.send_to(&rtp(1, 0, &[0x65, 0x88, 0x84]), addr).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while shared.session().is_none() && std::time::Instant::now() < deadline {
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
