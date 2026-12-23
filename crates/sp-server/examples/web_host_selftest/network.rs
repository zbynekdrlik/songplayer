//! What SongPlayer finds out about the names of the test.

use std::net::IpAddr;

use sp_server::presentation::web_address::{Network, System};

/// A server on the internet (TEST-NET-1: it is nowhere).
pub const FAR: &str = "192.0.2.7";

pub struct Net;

#[async_trait::async_trait]
impl Network for Net {
    fn own(&self) -> std::io::Result<Vec<IpAddr>> {
        System.own()
    }

    async fn resolve(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        let address = match host {
            // Leads to this PC, and SongPlayer sees it.
            "trap.test" => "127.0.0.1",
            // Lead to the internet when SongPlayer asks, `rebind.test` to
            // this PC when the browser asks a moment later.
            "page.test" | "other.test" | "rebind.test" => FAR,
            _ => return Ok(Vec::new()),
        };
        Ok(address.parse().into_iter().collect())
    }
}
