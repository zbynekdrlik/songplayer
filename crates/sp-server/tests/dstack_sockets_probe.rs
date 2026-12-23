//! TEMPORARY (#418): do dstack's RX flow sockets reach a child process?
#![cfg(windows)]

use std::net::{Ipv4Addr, UdpSocket};
use std::os::windows::io::{AsRawSocket, RawSocket};
use std::process::{Command, Stdio};
use std::sync::Arc;

use dstack::media::ring::Ring;
use dstack::media::rx::{Receiver, RxShared};
use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};

const IP: Ipv4Addr = Ipv4Addr::LOCALHOST;

fn inheritable(socket: RawSocket) -> bool {
    let mut flags = 0u32;
    // SAFETY: the socket is open; the call writes one u32.
    let ok = unsafe { GetHandleInformation(socket as usize as _, &mut flags) };
    assert_ne!(ok, 0);
    flags & HANDLE_FLAG_INHERIT != 0
}

/// The ports of `base`.. that are taken after `open` was made, a child was
/// started and `open`'s result was dropped.
fn taken_after<T>(base: u16, open: impl FnOnce() -> T) -> Vec<u16> {
    let held = open();
    let mut child = Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    drop(held);
    let taken = (base..base + 32)
        .filter(|p| UdpSocket::bind((IP, *p)).is_err())
        .collect();
    child.kill().unwrap();
    child.wait().unwrap();
    taken
}

fn shared(base: u16) -> Arc<RxShared> {
    let rings: Arc<[Ring]> = (0..2).map(|_| Ring::new()).collect();
    Arc::new(RxShared::new_at(48_000, IP, rings, Some(base)).unwrap())
}

#[test]
fn a_std_socket_and_its_clone() {
    let socket = UdpSocket::bind((IP, 0)).unwrap();
    let clone = socket.try_clone().unwrap();
    let got = (
        inheritable(socket.as_raw_socket()),
        inheritable(clone.as_raw_socket()),
    );
    assert_eq!(got, (false, false), "(bound, its try_clone)");
}

#[test]
fn a_std_clones_port_after_a_child_started() {
    let taken = taken_after(29700, || {
        let socket = UdpSocket::bind((IP, 29700)).unwrap();
        let clone = socket.try_clone().unwrap();
        (socket, clone)
    });
    assert_eq!(taken, Vec::<u16>::new());
}

#[test]
fn dstacks_rx_ports_without_its_receiver() {
    assert_eq!(taken_after(29800, || shared(29800)), Vec::<u16>::new());
}

#[test]
fn dstacks_rx_ports_with_its_receiver() {
    let taken = taken_after(29900, || {
        let shared = shared(29900);
        let receiver = Receiver::new(shared.clone()).unwrap();
        (shared, receiver)
    });
    assert_eq!(taken, Vec::<u16>::new());
}

#[test]
fn a_clone_made_not_inheritable_reaches_no_child() {
    let taken = taken_after(29600, || {
        let socket = UdpSocket::bind((IP, 29600)).unwrap();
        let clone = socket.try_clone().unwrap();
        // SAFETY: the clone is open.
        let ok = unsafe {
            windows_sys::Win32::Foundation::SetHandleInformation(
                clone.as_raw_socket() as usize as _,
                HANDLE_FLAG_INHERIT,
                0,
            )
        };
        assert_ne!(ok, 0);
        (socket, clone)
    });
    assert_eq!(taken, Vec::<u16>::new());
}
