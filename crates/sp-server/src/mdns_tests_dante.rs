//! #382: `sp.local` never names the Dante network, over the guard's own
//! answer from the same read of the PC's addresses.

use super::*;
use crate::dante_guard::{DanteGuard, leg::Iface};
use sp_core::audio_outputs::DanteDest;

fn ip(s: &str) -> Ipv4Addr {
    s.parse().unwrap()
}

fn at(name: &str, addr: &str, prefix: u8) -> Iface {
    Iface {
        name: name.to_string(),
        ip: ip(addr),
        prefix,
        index: None,
    }
}

fn guard(nic: Option<&str>, addr: &str) -> DanteGuard {
    let g = DanteGuard::default();
    g.configure(
        vec![],
        vec![DanteDest {
            device: "songplayer-snv".into(),
            ip: addr.into(),
            nic: nic.map(str::to_string),
            latency_ms: None,
        }],
    );
    g
}

/// The address advertised for the PC's addresses `pc` and default route.
fn advertised(g: &DanteGuard, pc: &[Iface], route: Option<&str>) -> Option<Ipv4Addr> {
    let view = g.observe(|| Ok(pc.to_vec())).unwrap();
    lan_ipv4(&view, route.map(ip))
}

/// resolume-snv, 22.12.2026 11:48:32 CET: the LAN lease was gone and
/// `Dante70` had just got 10.77.7.21 while the output still named
/// 10.77.7.107; `sp.local` was advertised as 10.77.7.21 for 30 s.
#[test]
fn the_renumbering_of_22_december_never_names_the_dante_card() {
    let lan = at("Ethernet 4", "10.77.9.201", 23);
    let old = at("Dante70", "10.77.7.107", 24);
    let new = at("Dante70", "10.77.7.21", 24);
    for nic in [None, Some("Dante70")] {
        let g = guard(nic, "10.77.7.107");
        assert_eq!(
            advertised(&g, &[old.clone(), lan.clone()], Some("10.77.9.201")),
            Some(ip("10.77.9.201"))
        );
        assert_eq!(
            advertised(&g, std::slice::from_ref(&new), None),
            None,
            "{nic:?}"
        );
        // The LAN is back under its new address.
        let lan = at("Ethernet 4", "10.77.9.21", 23);
        assert_eq!(
            advertised(&g, &[new.clone(), lan], Some("10.77.9.21")),
            Some(ip("10.77.9.21"))
        );
    }
}

/// The same into another subnet, and after a start during it: the guard has
/// no subnet that holds the new address, so nothing is guessed.
#[test]
fn a_dante_card_in_a_new_subnet_is_not_guessed_to_be_the_lan() {
    let new = at("Dante70", "10.88.7.21", 24);
    for nic in [None, Some("Dante70")] {
        let g = guard(nic, "10.77.7.107");
        assert_eq!(
            advertised(&g, std::slice::from_ref(&new), None),
            None,
            "{nic:?}"
        );
    }
}

/// A Dante card with a gateway (against the standard) holds the only default
/// route while the LAN is away: known by its name it is still not the LAN.
#[test]
fn a_default_route_through_the_dante_card_does_not_name_it() {
    let g = guard(Some("Dante70"), "");
    let new = at("Dante70", "10.88.7.21", 24);
    assert_eq!(advertised(&g, &[new], Some("10.88.7.21")), None);
}

/// The LAN is still found without a default route when the Dante card is
/// known, and on a PC with no Dante output.
#[test]
fn a_lan_without_a_gateway_is_still_named() {
    let pc = [
        at("Dante70", "10.77.7.21", 24),
        at("Ethernet 4", "10.77.9.21", 23),
    ];
    for g in [guard(Some("Dante70"), ""), guard(None, "10.77.7.21")] {
        assert_eq!(advertised(&g, &pc, None), Some(ip("10.77.9.21")));
    }
    let none = DanteGuard::default();
    none.configure(vec![], vec![]);
    assert_eq!(advertised(&none, &pc[1..], None), Some(ip("10.77.9.21")));
}

/// Until the outputs were read only the default route's address is taken.
#[test]
fn an_unread_guard_trusts_the_default_route_alone() {
    let pc = [
        at("Dante70", "10.77.7.21", 24),
        at("Ethernet 4", "10.77.9.21", 23),
    ];
    let g = DanteGuard::default();
    assert_eq!(advertised(&g, &pc, None), None);
    assert_eq!(
        advertised(&g, &pc, Some("10.77.9.21")),
        Some(ip("10.77.9.21"))
    );
    // Not an address of this PC, or a link-local one: none.
    assert_eq!(advertised(&g, &pc, Some("172.16.0.9")), None);
    let apipa = [at("Ethernet 4", "169.254.1.2", 16)];
    assert_eq!(advertised(&g, &apipa, Some("169.254.1.2")), None);
}

/// Second review of #382: the PC's addresses are listed off the runtime's
/// threads, and a listing that hangs keeps the address advertised.
#[tokio::test(flavor = "current_thread")]
async fn the_lan_address_is_read_off_the_async_threads() {
    let here = std::thread::current().id();
    let last = Some(ip("10.77.9.201"));
    let read = move || (std::thread::current().id() != here).then(|| ip("10.77.9.21"));
    assert_eq!(lan_ipv4_now(last, read).await, Some(ip("10.77.9.21")));
    assert_eq!(lan_ipv4_now(last, || None).await, None);
    let (release, hang) = std::sync::mpsc::channel::<()>();
    let hung = move || {
        let _ = hang.recv_timeout(Duration::from_secs(30));
        None
    };
    let since = std::time::Instant::now();
    assert_eq!(lan_ipv4_now(last, hung).await, last);
    assert!(since.elapsed() < Duration::from_secs(20));
    drop(release);
}
