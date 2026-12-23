//! Which addresses a page may open. SongPlayer's API listens on this PC, so no
//! page reaches a port of this PC: not over loopback, not over the PC's own
//! addresses. The one exception is the server of the built-in pages.
//!
//! Two layers: [`Reach::check`] refuses an address before the browser gets it;
//! [`Reach::resolver_rules`] stops everything a page opens by itself (images,
//! frames, `fetch`, WebSockets) inside Chromium's resolver. A foreign *name*
//! that resolves to this PC passes both.

use std::net::{IpAddr, Ipv4Addr};

use serde::{Deserialize, Serialize};
use url::{Host, Url};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reach {
    /// The built-in pages' server on 127.0.0.1, when one of them is shown.
    pub pages_port: Option<u16>,
    /// This PC's own addresses, on every adapter.
    pub own: Vec<IpAddr>,
}

impl Reach {
    /// Only `http` and `https`, and nothing on this PC.
    pub fn check(&self, address: &str) -> Result<(), String> {
        let url = Url::parse(address).map_err(|e| format!("the address {address}: {e}"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("not an http or https address: {address}"));
        }
        let host = url
            .host()
            .ok_or_else(|| format!("an address without a host: {address}"))?;
        let pages = matches!(host, Host::Ipv4(Ipv4Addr::LOCALHOST))
            && self.pages_port.is_some()
            && url.port_or_known_default() == self.pages_port;
        let here = match host {
            Host::Ipv4(ip) => self.is_here(IpAddr::V4(ip)),
            Host::Ipv6(ip) => self.is_here(IpAddr::V6(ip)),
            Host::Domain(name) => {
                let name = name.trim_end_matches('.');
                name == "localhost" || name.ends_with(".localhost")
            }
        };
        if here && !pages {
            return Err(format!("no page may reach this PC itself: {address}"));
        }
        Ok(())
    }

    fn is_here(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        ip.is_loopback() || ip.is_unspecified() || self.own.contains(&ip)
    }

    /// Chromium's `host-resolver-rules`: the first rule that fits counts, and
    /// an address given as a number goes through them too.
    pub fn resolver_rules(&self) -> String {
        let mut rules = Vec::new();
        if let Some(port) = self.pages_port {
            rules.push(format!("MAP 127.0.0.1:{port} 127.0.0.1:{port}"));
        }
        let mut blocked: Vec<String> = [
            "localhost",
            "*.localhost",
            "127.*",
            "0.0.0.0",
            "::1",
            "::",
            // Chromium writes ::ffff:127.0.0.1 as ::ffff:7f00:1.
            "::ffff:7f??:*",
            "::ffff:0:0",
        ]
        .map(String::from)
        .to_vec();
        for ip in &self.own {
            blocked.push(ip.to_string());
            if let IpAddr::V4(ip) = ip {
                let s = ip.to_ipv6_mapped().segments();
                blocked.push(format!("::ffff:{:x}:{:x}", s[6], s[7]));
            }
        }
        rules.extend(blocked.iter().map(|host| format!("MAP {host} ~NOTFOUND")));
        rules.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reach() -> Reach {
        Reach {
            pages_port: None,
            own: vec!["10.77.9.201".parse().unwrap(), "fe80::5".parse().unwrap()],
        }
    }

    #[test]
    fn web_addresses_are_opened_and_nothing_else() {
        for ok in [
            "http://a.sk",
            "https://a.sk/b?c",
            "HTTPS://A.SK",
            "http://10.77.9.202/",
        ] {
            assert_eq!(reach().check(ok), Ok(()), "{ok}");
        }
        for bad in [
            "",
            "http://",
            "file:///c:/x",
            "chrome://crash",
            "javascript:1",
            "a.sk",
        ] {
            assert!(reach().check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn this_pc_is_refused_however_it_is_written() {
        for bad in [
            "http://127.0.0.1:8920/",
            "http://127.9.9.9/",
            "http://2130706433/",
            "http://0x7f.1:8920/",
            "http://0.0.0.0:8920/",
            "http://localhost:8920/",
            "http://LOCALHOST./",
            "http://a.localhost/",
            "http://[::1]:8920/",
            "http://[::ffff:127.0.0.1]/",
            "http://10.77.9.201:8920/",
            "http://[::ffff:10.77.9.201]/",
            "http://[fe80::5]/",
        ] {
            assert!(reach().check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_the_built_in_pages_port_is_open() {
        let r = Reach {
            pages_port: Some(5000),
            ..reach()
        };
        assert_eq!(r.check("http://127.0.0.1:5000/numbered"), Ok(()));
        for bad in [
            "http://127.0.0.1:8920/",
            "http://localhost:5000/",
            "http://127.0.0.1/",
        ] {
            assert!(r.check(bad).is_err(), "{bad}");
        }
        assert!(
            r.resolver_rules()
                .starts_with("MAP 127.0.0.1:5000 127.0.0.1:5000, MAP localhost ~NOTFOUND")
        );
    }

    #[test]
    fn the_resolver_rules_name_this_pcs_addresses() {
        let rules = reach().resolver_rules();
        assert!(!rules.contains("MAP 127.0.0.1:"));
        for host in ["127.*", "::1", "10.77.9.201", "::ffff:a4d:9c9", "fe80::5"] {
            assert!(rules.contains(&format!("MAP {host} ~NOTFOUND")), "{host}");
        }
    }
}
