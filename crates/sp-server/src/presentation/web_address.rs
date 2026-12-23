//! #415: which addresses a page may have. SongPlayer's API listens on this
//! PC, so no page may lead to it: not over loopback, not over one of the
//! PC's own addresses, not through a name that resolves to one of them.
//! Link-local addresses are refused too.
//!
//! Asked when a page is saved and each time it is opened. A name can lead
//! elsewhere later, so the page host's proxy (`web_host::proxy`) asks [`find`]
//! at every connection and dials only the addresses that were judged.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use reqwest::Url;
use sp_core::web_page::WebPageError;
use tokio::net::TcpStream;

/// How long a name may take to resolve.
const RESOLVE_WAITS: Duration = Duration::from_secs(5);

/// Where names and this PC's own addresses are read (the system's, or a
/// test's).
#[async_trait::async_trait]
pub trait Network: Sync {
    /// This PC's addresses, on every adapter.
    fn own(&self) -> std::io::Result<Vec<IpAddr>>;
    /// The addresses of `host`.
    async fn resolve(&self, host: &str) -> std::io::Result<Vec<IpAddr>>;
    /// A connection to a server (a test's leads to its own).
    async fn connect(&self, server: SocketAddr) -> std::io::Result<TcpStream> {
        TcpStream::connect(server).await
    }
}

/// The system's own.
pub struct System;

#[async_trait::async_trait]
impl Network for System {
    fn own(&self) -> std::io::Result<Vec<IpAddr>> {
        Ok(if_addrs::get_if_addrs()?.iter().map(|i| i.ip()).collect())
    }

    async fn resolve(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        let found = tokio::time::timeout(RESOLVE_WAITS, tokio::net::lookup_host((host, 0)));
        Ok(found.await??.map(|a| a.ip()).collect())
    }
}

/// Why an address is not taken.
#[derive(Debug, thiserror::Error)]
pub enum AddressError {
    #[error("{}", .0.text())]
    Refused(WebPageError),
    /// This PC's own addresses could not be read, so nothing is let through.
    #[error("this PC's own addresses could not be read: {0}")]
    Own(std::io::Error),
}

/// `address` as a browser reads it, when it leads to a web server that is
/// not this PC.
pub async fn check(address: &str, network: &dyn Network) -> Result<Url, AddressError> {
    let refused = |why| Err(AddressError::Refused(why));
    let Ok(url) = Url::parse(address) else {
        return refused(WebPageError::Address);
    };
    if !matches!(url.scheme(), "http" | "https") {
        return refused(WebPageError::Scheme);
    }
    let Some(host) = url.host_str() else {
        return refused(WebPageError::Address);
    };
    // The parser has already written every spelling of an IPv4 address
    // (0x7f.1, 2130706433) as four numbers, and IPv6 in brackets.
    find(host, network).await?;
    Ok(url)
}

/// The addresses of the server `host`, none of them this PC.
pub async fn find(host: &str, network: &dyn Network) -> Result<Vec<IpAddr>, AddressError> {
    let refused = |why| Err(AddressError::Refused(why));
    let name = host.trim_start_matches('[').trim_end_matches([']', '.']);
    let name = name.to_ascii_lowercase();
    if name == "localhost" || name.ends_with(".localhost") {
        return refused(WebPageError::ThisPc);
    }
    let found = match name.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => match network.resolve(&name).await {
            Ok(found) if !found.is_empty() => found,
            Ok(_) => return refused(WebPageError::NotFound),
            Err(e) => {
                tracing::warn!(host, %e, "web page: the name was not found");
                return refused(WebPageError::NotFound);
            }
        },
    };
    let own = network.own().map_err(AddressError::Own)?;
    if found.iter().any(|ip| is_here(*ip, &own)) {
        return refused(WebPageError::ThisPc);
    }
    Ok(found)
}

/// Loopback, "this host" (0.x.x.x, ::), link-local or one of `own`, also
/// when an IPv4 address is written as an IPv6 one.
fn is_here(ip: IpAddr, own: &[IpAddr]) -> bool {
    let ip = as_ipv4(ip);
    let special = match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_link_local() || v4.octets()[0] == 0,
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || v6.is_unicast_link_local(),
    };
    special || own.iter().any(|own| own.to_canonical() == ip)
}

/// The IPv4 address an IPv6 one leads to: `::ffff:a.b.c.d`, the old
/// `::a.b.c.d`, a NAT64 gateway's `64:ff9b::a.b.c.d` and 6to4 (`2002:`).
fn as_ipv4(ip: IpAddr) -> IpAddr {
    let ip = ip.to_canonical();
    let IpAddr::V6(v6) = ip else { return ip };
    let from = match v6.segments() {
        [0, 0, 0, 0, 0, 0, high, _] if high != 0 => 12,
        [0x64, 0xff9b, 0, 0, 0, 0, ..] => 12,
        [0x2002, ..] => 2,
        _ => return ip,
    };
    let all = v6.octets();
    IpAddr::from([all[from], all[from + 1], all[from + 2], all[from + 3]])
}

#[cfg(test)]
#[path = "web_address_tests.rs"]
mod tests;
