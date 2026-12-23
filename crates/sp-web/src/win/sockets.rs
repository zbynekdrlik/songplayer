//! Which process has which socket: what the browser touches ([`find`]), and
//! who is at the other end of a connection inside this PC ([`owner`]).

use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP_STATE_LISTEN, MIB_TCP6ROW_OWNER_PID,
    MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, MIB_UDP6ROW_OWNER_PID,
    MIB_UDP6TABLE_OWNER_PID, MIB_UDPROW_OWNER_PID, MIB_UDPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
    UDP_TABLE_OWNER_PID,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

/// The first port Windows gives to a socket that asks for any.
const FIRST_ANY_PORT: u16 = 49152;

/// `(kind, local address, process id)`.
pub type Found = (&'static str, String, u32);

/// A port in network order, in the low half of the table's field.
fn port(field: u32) -> u16 {
    u16::from_be((field & 0xffff) as u16)
}

/// The address, and the port when somebody chose it.
fn name(address: IpAddr, port: u16) -> String {
    let any = if port >= FIRST_ANY_PORT {
        "any".to_string()
    } else {
        port.to_string()
    };
    format!("{address} port {any}")
}

fn v4(field: u32) -> IpAddr {
    IpAddr::V4(Ipv4Addr::from(field.to_ne_bytes()))
}

fn v6(field: [u8; 16]) -> IpAddr {
    IpAddr::V6(Ipv6Addr::from(field))
}

/// Read one of Windows' tables: a row count, then the rows from `at`.
fn rows<R: Copy>(
    at: usize,
    call: impl Fn(Option<*mut c_void>, *mut u32) -> u32,
) -> Result<Vec<R>, String> {
    let mut size = 0u32;
    let mut buffer: Vec<u64> = Vec::new();
    // The table can grow between the question for its size and the read.
    for _ in 0..10 {
        let data = (!buffer.is_empty()).then(|| buffer.as_mut_ptr().cast::<c_void>());
        let answer = call(data, &mut size);
        if answer == NO_ERROR.0 && !buffer.is_empty() {
            let bytes = buffer.len() * 8;
            // SAFETY: the call filled the buffer: a u32 count, then `count`
            // rows of `R` from `at`. The count is held to what fits.
            unsafe {
                let count = *buffer.as_ptr().cast::<u32>() as usize;
                let fits = bytes.saturating_sub(at) / size_of::<R>();
                let first = buffer.as_ptr().cast::<u8>().add(at).cast::<R>();
                return Ok(std::slice::from_raw_parts(first, count.min(fits)).to_vec());
            }
        }
        if answer != ERROR_INSUFFICIENT_BUFFER.0 && answer != NO_ERROR.0 {
            return Err(format!("the socket table: error {answer}"));
        }
        size += 4096;
        buffer = vec![0; (size as usize).div_ceil(8)];
        size = (buffer.len() * 8) as u32;
    }
    Err("the socket table kept growing".to_string())
}

pub fn find(pids: &[u32]) -> Result<Vec<Found>, String> {
    let (inet, inet6) = (u32::from(AF_INET.0), u32::from(AF_INET6.0));
    // SAFETY (all four): the call writes at most `size` bytes into the buffer
    // `rows` hands it, or only the needed size when there is none.
    let udp = |family| {
        move |data, size| unsafe {
            GetExtendedUdpTable(data, size, false, family, UDP_TABLE_OWNER_PID, 0)
        }
    };
    let tcp = |family| {
        move |data, size| unsafe {
            GetExtendedTcpTable(data, size, false, family, TCP_TABLE_OWNER_PID_ALL, 0)
        }
    };
    let mut all: Vec<Found> = Vec::new();
    for r in rows::<MIB_UDPROW_OWNER_PID>(offset_of!(MIB_UDPTABLE_OWNER_PID, table), udp(inet))? {
        let local = name(v4(r.dwLocalAddr), port(r.dwLocalPort));
        all.push(("udp", local, r.dwOwningPid));
    }
    for r in rows::<MIB_UDP6ROW_OWNER_PID>(offset_of!(MIB_UDP6TABLE_OWNER_PID, table), udp(inet6))?
    {
        let local = name(v6(r.ucLocalAddr), port(r.dwLocalPort));
        all.push(("udp", local, r.dwOwningPid));
    }
    for r in rows::<MIB_TCPROW_OWNER_PID>(offset_of!(MIB_TCPTABLE_OWNER_PID, table), tcp(inet))? {
        let local = name(v4(r.dwLocalAddr), port(r.dwLocalPort));
        all.push(("tcp", local, r.dwOwningPid));
    }
    for r in rows::<MIB_TCP6ROW_OWNER_PID>(offset_of!(MIB_TCP6TABLE_OWNER_PID, table), tcp(inet6))?
    {
        let local = name(v6(r.ucLocalAddr), port(r.dwLocalPort));
        all.push(("tcp", local, r.dwOwningPid));
    }
    all.retain(|(_, _, pid)| pids.contains(pid));
    Ok(all)
}

/// Every IPv4 TCP socket of this PC.
fn tcp4() -> Result<Vec<MIB_TCPROW_OWNER_PID>, String> {
    let family = u32::from(AF_INET.0);
    rows(offset_of!(MIB_TCPTABLE_OWNER_PID, table), |data, size| {
        // SAFETY: as in `find`.
        unsafe { GetExtendedTcpTable(data, size, false, family, TCP_TABLE_OWNER_PID_ALL, 0) }
    })
}

/// The process whose own IPv4 socket is at `from` and leads to `to`.
pub fn owner(from: SocketAddr, to: SocketAddr) -> Result<Option<u32>, String> {
    let is =
        |a: SocketAddr, address: u32, field: u32| a.ip() == v4(address) && a.port() == port(field);
    let found = tcp4()?
        .into_iter()
        .find(|r| is(from, r.dwLocalAddr, r.dwLocalPort) && is(to, r.dwRemoteAddr, r.dwRemotePort));
    Ok(found.map(|r| r.dwOwningPid))
}

/// The IPv4 ports process `pid` listens on.
pub fn listening(pid: u32) -> Result<Vec<u16>, String> {
    let mut all = tcp4()?;
    all.retain(|r| r.dwOwningPid == pid && r.dwState == MIB_TCP_STATE_LISTEN.0 as u32);
    Ok(all.iter().map(|r| port(r.dwLocalPort)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The control of "no discovery socket": the search does see one.
    #[test]
    fn an_open_socket_is_found_with_its_address() {
        let me = std::process::id();
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let tcp = std::net::TcpListener::bind("[::1]:0").unwrap();
        let found = find(&[me]).unwrap();
        let has = |kind, local: String| found.contains(&(kind, local, me));
        let ip = |a: std::net::SocketAddr| name(a.ip(), a.port());
        assert!(has("udp", ip(udp.local_addr().unwrap())), "{found:?}");
        assert!(has("tcp", ip(tcp.local_addr().unwrap())), "{found:?}");
        assert_eq!(find(&[]).unwrap(), []);
    }

    #[test]
    fn a_connection_inside_this_pc_has_an_owner() {
        let me = std::process::id();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let to = server.local_addr().unwrap();
        assert!(listening(me).unwrap().contains(&to.port()));
        let ours = std::net::TcpStream::connect(to).unwrap();
        let from = ours.local_addr().unwrap();
        assert_eq!(owner(from, to), Ok(Some(me)));
        assert!(!listening(me).unwrap().contains(&from.port()));
        assert_eq!(owner(from, from), Ok(None));
    }

    #[test]
    fn a_chosen_port_is_named_and_a_given_one_is_not() {
        let a = v4(u32::from_ne_bytes([10, 0, 0, 1]));
        assert_eq!(name(a, 5353), "10.0.0.1 port 5353");
        assert_eq!(name(a, 50000), "10.0.0.1 port any");
        assert_eq!(port(u32::from(5353u16.to_be())), 5353);
    }
}
