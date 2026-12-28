//! What SongPlayer finds out about the names of the test.

use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Mutex, PoisonError};

use sp_server::presentation::web_address::{Network, System};
use tokio::net::TcpStream;

/// A server on the internet (TEST-NET-1: it is nowhere).
pub const FAR: &str = "192.0.2.7";

/// The port of the test's server on loopback: the only one that is found at [`FAR`].
pub static SERVER: AtomicU16 = AtomicU16::new(0);

/// Servers that no page of the test names: the browser asked for them itself.
static UNASKED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

pub fn unasked() -> Vec<String> {
    let all = UNASKED.lock().unwrap_or_else(PoisonError::into_inner);
    all.iter().cloned().collect()
}

pub struct Net;

#[async_trait::async_trait]
impl Network for Net {
    fn own(&self) -> io::Result<Vec<IpAddr>> {
        System.own()
    }

    async fn resolve(&self, host: &str) -> io::Result<Vec<IpAddr>> {
        let address = match host {
            // Leads to this PC, and SongPlayer sees it.
            "trap.test" => "127.0.0.1",
            // Lead to the internet when SongPlayer asks, `rebind.test` to
            // this PC when the browser asks a moment later.
            "page.test" | "other.test" | "rebind.test" => FAR,
            _ => {
                let mut all = UNASKED.lock().unwrap_or_else(PoisonError::into_inner);
                all.insert(host.to_string());
                return Ok(Vec::new());
            }
        };
        Ok(address.parse().into_iter().collect())
    }

    async fn connect(&self, server: SocketAddr) -> io::Result<TcpStream> {
        let known = server.ip().to_string() == FAR || server.ip() == Ipv4Addr::LOCALHOST;
        if !known || SERVER.load(Ordering::Relaxed) != server.port() {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
        TcpStream::connect((Ipv4Addr::LOCALHOST, server.port())).await
    }
}
