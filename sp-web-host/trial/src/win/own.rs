//! This PC's own addresses, on every adapter.

use std::net::{IpAddr, ToSocketAddrs};

/// Windows resolves its own computer name to the addresses of all adapters.
pub fn addresses() -> Result<Vec<IpAddr>, String> {
    let name = std::env::var("COMPUTERNAME").map_err(|e| format!("this PC's name: {e}"))?;
    let found = (name.as_str(), 0)
        .to_socket_addrs()
        .map_err(|e| format!("the addresses of {name}: {e}"))?;
    let mut all: Vec<IpAddr> = found.map(|a| a.ip()).collect();
    all.sort();
    all.dedup();
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_of_the_default_route_is_one_of_them() {
        // Connecting a UDP socket sends nothing; it only picks the route.
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        socket.connect("192.0.2.1:9").unwrap();
        let route = socket.local_addr().unwrap().ip();
        let own = addresses().unwrap();
        assert!(own.contains(&route), "{route} is not in {own:?}");
    }
}
