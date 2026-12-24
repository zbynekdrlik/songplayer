//! #418: a program SongPlayer starts gets none of its sockets. A child that
//! inherited one keeps its port taken after SongPlayer ended, and the next
//! SongPlayer cannot bind it.
#![cfg(windows)]

use std::net::{Ipv4Addr, UdpSocket};
use std::os::windows::io::{AsRawSocket, RawSocket};
use std::process::{Command, Stdio};
use std::sync::Arc;

use dstack::media::ring::Ring;
use dstack::media::rx::{Receiver, RxShared};
use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};

/// Whether a child process started now would get this socket.
fn inheritable(socket: RawSocket) -> bool {
    let mut flags = 0u32;
    // SAFETY: the callers' sockets are open; the call writes one u32.
    let ok = unsafe { GetHandleInformation(socket as usize as _, &mut flags) };
    assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
    flags & HANDLE_FLAG_INHERIT != 0
}

#[tokio::test]
async fn no_child_gets_a_socket_of_the_server() {
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let to = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(tokio::net::TcpStream::connect(to), listener.accept());
    let (client, (accepted, _)) = (client.unwrap(), accepted.unwrap());
    let got = [
        ("udp", inheritable(udp.as_raw_socket())),
        ("listener", inheritable(listener.as_raw_socket())),
        ("client", inheritable(client.as_raw_socket())),
        ("accepted", inheritable(accepted.as_raw_socket())),
    ];
    assert_eq!(got.map(|(_, i)| i), [false; 4], "{got:?}");
}

/// dstack#664: the native Dante output's receive ports are free the moment it
/// closed, though a program started while it was open still runs (`uxplay.exe`
/// always does).
#[test]
fn a_closed_dante_receiver_leaves_no_port_to_a_running_child() {
    const IP: Ipv4Addr = Ipv4Addr::LOCALHOST;
    // Ports from 29600 on: below the ones a real device takes (29800).
    const BASE: u16 = 29_600;
    let rings: Arc<[Ring]> = (0..2).map(|_| Ring::new()).collect();
    let shared = Arc::new(RxShared::new_at(48_000, IP, rings, Some(BASE)).unwrap());
    let receiver = Receiver::new(shared.clone()).unwrap();
    assert!(UdpSocket::bind((IP, BASE)).is_err(), "the receiver is open");
    let mut child = Command::new("ping")
        .args(["-n", "30", "127.0.0.1"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    drop(receiver);
    drop(shared);
    let taken: Vec<u16> = (BASE..BASE + 32)
        .filter(|port| UdpSocket::bind((IP, *port)).is_err())
        .collect();
    let runs = child.try_wait().unwrap().is_none();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(runs, "the child still ran");
    assert_eq!(taken, [0u16; 0]);
}
