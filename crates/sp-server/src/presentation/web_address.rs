//! #415: which addresses a page may have. SongPlayer's API listens on this
//! PC, so no page may lead to it: not over loopback, not over one of the
//! PC's own addresses, not through a name that resolves to one of them.
//! Link-local addresses are refused too.
//!
//! Asked when a page is saved. A name can lead elsewhere later, so the page
//! host asks [`check`] again each time it opens an address.

use std::net::IpAddr;
use std::time::Duration;

use reqwest::Url;
use sp_core::web_page::WebPageError;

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
    let name = host.trim_start_matches('[').trim_end_matches([']', '.']);
    if name == "localhost" || name.ends_with(".localhost") {
        return refused(WebPageError::ThisPc);
    }
    let found = match name.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => match network.resolve(name).await {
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
    Ok(url)
}

/// Loopback, "this host" (0.x.x.x, ::), link-local or one of `own`, also
/// when an IPv4 address is written as an IPv6 one.
fn is_here(ip: IpAddr, own: &[IpAddr]) -> bool {
    let ip = ip.to_canonical();
    let special = match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_link_local() || v4.octets()[0] == 0,
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || v6.is_unicast_link_local(),
    };
    special || own.iter().any(|own| own.to_canonical() == ip)
}

#[cfg(test)]
#[path = "web_address_tests.rs"]
mod tests;
