//! NDI must never appear on the Dante network. The recorder connects to one
//! address, refused beforehand when it lies there, and reads its own
//! process's endpoints while it runs: one in that subnet ends the take.
//!
//! An IPv6 socket counts by the IPv4 address it is mapped to
//! (`::ffff:a.b.c.d`). A native IPv6 address lies in no IPv4 subnet, so it is
//! not judged: the source is given by its IPv4 address, and SongPlayer's own
//! Dante guard judges by IPv4 subnets too.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::str::FromStr;

/// An IPv4 subnet, `a.b.c.d/bits`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Subnet {
    net: Ipv4Addr,
    bits: u32,
}

impl FromStr for Subnet {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let parsed = s.split_once('/').and_then(|(net, bits)| {
            let bits = bits.parse().ok().filter(|&b: &u32| b <= 32)?;
            Some(Self {
                net: net.parse().ok()?,
                bits,
            })
        });
        parsed.ok_or_else(|| format!("{s:?} is no IPv4 subnet (a.b.c.d/bits)"))
    }
}

impl std::fmt::Display for Subnet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.net, self.bits)
    }
}

impl Subnet {
    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        // A shift by all 32 bits (`/0`) leaves nothing to compare.
        let network = |ip: Ipv4Addr| u32::from(ip).checked_shr(32 - self.bits);
        network(ip) == network(self.net)
    }
}

/// `url` (`a.b.c.d:port`, as SongPlayer's finder reports it) when it lies
/// outside `forbidden`; else why not.
pub fn check_url(url: &str, forbidden: Option<Subnet>) -> Result<(), String> {
    let address: SocketAddrV4 = url
        .parse()
        .map_err(|_| format!("{url:?} is no IPv4 address with a port"))?;
    match forbidden {
        Some(subnet) if subnet.contains(*address.ip()) => {
            Err(format!("the source is listed at {url}, inside {subnet}"))
        }
        _ => Ok(()),
    }
}

/// One endpoint of this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub protocol: &'static str,
    pub local: SocketAddr,
    /// A TCP connection's other end.
    pub remote: Option<SocketAddr>,
}

/// The IPv4 address `ip` is or is mapped to.
fn as_v4(ip: IpAddr) -> Option<Ipv4Addr> {
    match ip {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(ip) => ip.to_ipv4_mapped(),
    }
}

/// The first endpoint with an end in `subnet`, named.
pub fn in_subnet(endpoints: &[Endpoint], subnet: Subnet) -> Option<String> {
    let inside = |end: SocketAddr| as_v4(end.ip()).is_some_and(|ip| subnet.contains(ip));
    let hit = endpoints
        .iter()
        .find(|e| inside(e.local) || e.remote.is_some_and(inside))?;
    let remote = hit.remote.map_or(String::new(), |r| format!(" to {r}"));
    Some(format!(
        "NDI on the forbidden network {subnet}: {} {}{remote}",
        hit.protocol, hit.local
    ))
}

/// This process's IPv4 and IPv6 endpoints, from Windows' own tables.
#[cfg(windows)]
#[cfg_attr(test, mutants::skip)] // Windows only; its own test runs in Build (Windows)
pub fn own_endpoints() -> Result<Vec<Endpoint>, String> {
    use std::net::{Ipv6Addr, SocketAddrV6};
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID,
        MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
    };
    use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

    let pid = std::process::id();
    let (v4, v6) = (u32::from(AF_INET.0), u32::from(AF_INET6.0));
    // Both in network byte order; the port in the low 16 bits.
    let port = |port: u32| u16::from_be(port as u16);
    let address = |ip: u32, p: u32| {
        SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(u32::from_be(ip)), port(p)))
    };
    let address6 = |ip: [u8; 16], scope: u32, p: u32| {
        SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::from(ip), port(p), 0, scope))
    };
    // SAFETY (all four): `table` hands a buffer of `size` bytes; the calls
    // write at most that and return the rows of the type named here.
    let udp: Vec<MIB_UDPROW_OWNER_PID> = table("GetExtendedUdpTable", |buffer, size| unsafe {
        GetExtendedUdpTable(Some(buffer), size, false, v4, UDP_TABLE_OWNER_PID, 0)
    })?;
    let udp6: Vec<MIB_UDP6ROW_OWNER_PID> = table("GetExtendedUdpTable6", |buffer, size| unsafe {
        GetExtendedUdpTable(Some(buffer), size, false, v6, UDP_TABLE_OWNER_PID, 0)
    })?;
    let tcp: Vec<MIB_TCPROW_OWNER_PID> = table("GetExtendedTcpTable", |buffer, size| unsafe {
        GetExtendedTcpTable(Some(buffer), size, false, v4, TCP_TABLE_OWNER_PID_ALL, 0)
    })?;
    let tcp6: Vec<MIB_TCP6ROW_OWNER_PID> = table("GetExtendedTcpTable6", |buffer, size| unsafe {
        GetExtendedTcpTable(Some(buffer), size, false, v6, TCP_TABLE_OWNER_PID_ALL, 0)
    })?;
    let mut own = Vec::new();
    let mut add = |owner: u32, protocol, local, remote| {
        if owner == pid {
            own.push(Endpoint {
                protocol,
                local,
                remote,
            });
        }
    };
    for r in &udp {
        let local = address(r.dwLocalAddr, r.dwLocalPort);
        add(r.dwOwningPid, "UDP", local, None);
    }
    for r in &udp6 {
        let local = address6(r.ucLocalAddr, r.dwLocalScopeId, r.dwLocalPort);
        add(r.dwOwningPid, "UDP", local, None);
    }
    for r in &tcp {
        let local = address(r.dwLocalAddr, r.dwLocalPort);
        let remote = address(r.dwRemoteAddr, r.dwRemotePort);
        add(r.dwOwningPid, "TCP", local, Some(remote));
    }
    for r in &tcp6 {
        let local = address6(r.ucLocalAddr, r.dwLocalScopeId, r.dwLocalPort);
        let remote = address6(r.ucRemoteAddr, r.dwRemoteScopeId, r.dwRemotePort);
        add(r.dwOwningPid, "TCP", local, Some(remote));
    }
    Ok(own)
}

/// Read one of the IP helper's tables: a `u32` row count, then the rows, all
/// of `u32` and byte fields.
#[cfg(windows)]
#[cfg_attr(test, mutants::skip)] // Windows only, as own_endpoints
fn table<Row: Copy>(
    name: &str,
    read: impl Fn(*mut std::ffi::c_void, *mut u32) -> u32,
) -> Result<Vec<Row>, String> {
    use std::mem::{align_of, size_of};
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};

    const { assert!(align_of::<Row>() == align_of::<u32>()) };
    let mut words = vec![0u32; 16 * 1024];
    for _ in 0..8 {
        let mut size = (words.len() * size_of::<u32>()) as u32;
        let rc = read(words.as_mut_ptr().cast(), &mut size);
        if rc == ERROR_INSUFFICIENT_BUFFER.0 {
            // The table is larger: its size, and room for it to grow.
            words = vec![0; size as usize / size_of::<u32>() + 4096];
            continue;
        }
        if rc != NO_ERROR.0 {
            return Err(format!("{name} failed: error {rc}"));
        }
        let count = words[0] as usize;
        let rows = &words[1..];
        if count * size_of::<Row>() > std::mem::size_of_val(rows) {
            return Err(format!("{name}: {count} rows do not fit its buffer"));
        }
        // SAFETY: `count` rows of plain `u32` and byte fields lie in `rows` (checked
        // above), aligned as `u32` (asserted above).
        return Ok(
            unsafe { std::slice::from_raw_parts(rows.as_ptr().cast::<Row>(), count) }.to_vec(),
        );
    }
    Err(format!("{name}: the table kept growing"))
}

/// Elsewhere there is no reader: the proof fails instead of passing unread.
#[cfg(not(windows))]
pub fn own_endpoints() -> Result<Vec<Endpoint>, String> {
    Err("reading this process's endpoints is implemented on Windows only".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subnet(s: &str) -> Subnet {
        s.parse().unwrap()
    }

    fn endpoint(local: &str, remote: Option<&str>) -> Endpoint {
        Endpoint {
            protocol: "TCP",
            local: local.parse().unwrap(),
            remote: remote.map(|r| r.parse().unwrap()),
        }
    }

    #[test]
    fn a_subnet_holds_its_own_addresses_only() {
        let dante = subnet("10.77.7.0/24");
        assert!(dante.contains(Ipv4Addr::new(10, 77, 7, 107)));
        assert!(!dante.contains(Ipv4Addr::new(10, 77, 8, 107)));
        assert!(!dante.contains(Ipv4Addr::new(10, 77, 6, 255)));
        let wide = subnet("10.77.8.0/23");
        assert!(wide.contains(Ipv4Addr::new(10, 77, 9, 201)));
        assert!(!wide.contains(Ipv4Addr::new(10, 77, 7, 107)));
        let host = subnet("10.77.7.107/32");
        assert!(host.contains(Ipv4Addr::new(10, 77, 7, 107)));
        assert!(!host.contains(Ipv4Addr::new(10, 77, 7, 106)));
        assert!(subnet("0.0.0.0/0").contains(Ipv4Addr::new(192, 0, 2, 1)));
        assert_eq!(dante.to_string(), "10.77.7.0/24");
    }

    #[test]
    fn a_text_that_is_no_subnet_is_refused() {
        for bad in ["10.77.7.0", "10.77.7.0/33", "10.77.7/24", "x/24", ""] {
            assert!(Subnet::from_str(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_address_on_the_forbidden_network_is_refused() {
        let dante = Some(subnet("10.77.7.0/24"));
        assert_eq!(check_url("10.77.9.201:5961", dante), Ok(()));
        assert_eq!(check_url("10.77.7.107:5961", None), Ok(()));
        assert_eq!(
            check_url("10.77.7.107:5961", dante).unwrap_err(),
            "the source is listed at 10.77.7.107:5961, inside 10.77.7.0/24"
        );
        assert!(
            check_url("resolume-snv:5961", dante)
                .unwrap_err()
                .contains("is no IPv4 address")
        );
    }

    #[test]
    fn an_endpoint_with_either_end_there_is_named() {
        let dante = subnet("10.77.7.0/24");
        let lan = endpoint("10.77.9.201:50000", Some("10.77.9.201:5961"));
        let any = endpoint("0.0.0.0:5353", None);
        assert_eq!(in_subnet(&[any, lan], dante), None);
        let bound = endpoint("10.77.7.107:5353", None);
        assert_eq!(
            in_subnet(&[any, bound], dante).unwrap(),
            "NDI on the forbidden network 10.77.7.0/24: TCP 10.77.7.107:5353"
        );
        let out = endpoint("10.77.9.201:50000", Some("10.77.7.107:5961"));
        assert_eq!(
            in_subnet(&[out], dante).unwrap(),
            "NDI on the forbidden network 10.77.7.0/24: TCP 10.77.9.201:50000 to 10.77.7.107:5961"
        );
    }

    #[test]
    fn an_ipv6_socket_counts_by_the_ipv4_address_it_is_mapped_to() {
        let dante = subnet("10.77.7.0/24");
        let any = endpoint("[::]:5353", None);
        let native = endpoint("[fe80::1]:5353", Some("[fe80::2]:80"));
        assert_eq!(in_subnet(&[any, native], dante), None);
        let mapped = endpoint(
            "[::ffff:10.77.9.201]:50000",
            Some("[::ffff:10.77.7.107]:5961"),
        );
        assert_eq!(
            in_subnet(&[any, mapped], dante).unwrap(),
            "NDI on the forbidden network 10.77.7.0/24: \
             TCP [::ffff:10.77.9.201]:50000 to [::ffff:10.77.7.107]:5961"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn without_a_reader_the_proof_fails() {
        assert!(own_endpoints().unwrap_err().contains("Windows only"));
    }

    /// The tables of the machine the test runs on, read for real.
    #[cfg(windows)]
    #[test]
    fn windows_lists_a_socket_this_process_opened() {
        for ip in ["127.0.0.1", "[::1]"] {
            let udp = std::net::UdpSocket::bind(format!("{ip}:0")).unwrap();
            let tcp = std::net::TcpListener::bind(format!("{ip}:0")).unwrap();
            let own = own_endpoints().unwrap();
            let has = |protocol, address| {
                own.iter()
                    .any(|e| e.protocol == protocol && e.local == address)
            };
            assert!(has("UDP", udp.local_addr().unwrap()), "{ip}");
            assert!(has("TCP", tcp.local_addr().unwrap()), "{ip}");
        }
    }
}
