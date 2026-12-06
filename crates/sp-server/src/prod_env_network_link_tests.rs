//! #346 part 2: the negotiated link of the adapter that carries a Dante leg
//! against its entry of dstack's NIC standard (the pinned crate's file),
//! over resolume-snv's layout (`Ethernet 4` RTL8156B under `Dante70`).

use sp_core::prod_env::EnvProblem;
use sp_core::prod_env::network::NetProblem;

use super::super::{NetworkFacts, snv_example};
use super::{duplex_text, problems, speed_text};
use crate::prod_env::audio::read::wired::nic_standard::{EntryValue, embedded};

const RTL8156: &str = r"USB\VID_0BDA&PID_8156\4F13005C8C";
const RTL8125: &str = r"PCI\VEN_10EC&DEV_8125&SUBSYS_0";
const VLAN: &str = r"RTK_VLANMP\0";

/// Every adapter's link as the entry of `hardware_id` wants it.
fn all(hardware_id: &'static str) -> impl Fn(&str) -> Option<&'static [EntryValue]> {
    move |_| embedded().unwrap().link_for(hardware_id)
}

/// resolume-snv's entries: `Ethernet 4` the RTL8156B, `Dante70` Realtek's
/// VLAN adapter (an entry with no link).
fn snv_wants(name: &str) -> Option<&'static [EntryValue]> {
    let id = match name {
        "Ethernet 4" => RTL8156,
        "Dante70" => VLAN,
        _ => return None,
    };
    embedded().unwrap().link_for(id)
}

fn with_link(speed: Option<u64>, full: Option<bool>) -> NetworkFacts {
    let mut f = snv_example();
    let nic = &mut f.physical.as_mut().unwrap()[0];
    assert_eq!(nic.name, "Ethernet 4");
    (nic.speed, nic.full_duplex) = (speed, full);
    f
}

fn slow(speed: &str, wanted: &[&str]) -> EnvProblem {
    EnvProblem::Network(NetProblem::LinkSlow {
        nic: "Ethernet 4".to_string(),
        speed: speed.to_string(),
        wanted: wanted.iter().map(|w| w.to_string()).collect(),
    })
}

fn half() -> EnvProblem {
    EnvProblem::Network(NetProblem::LinkHalfDuplex {
        nic: "Ethernet 4".to_string(),
    })
}

/// `Get-NetAdapter`'s `LinkSpeed` text, the one the file's `expected` names.
#[test]
fn a_speed_reads_as_get_netadapter_shows_it() {
    for (bps, text) in [
        (2_500_000_000, "2.5 Gbps"),
        (10_000_000_000, "10 Gbps"),
        (1_000_000_000, "1 Gbps"),
        (999_999_999, "999.999999 Mbps"),
        (100_000_000, "100 Mbps"),
        (1_000_000, "1 Mbps"),
        (1_500, "1.5 Kbps"),
        (1_000, "1 Kbps"),
        (999, "999 bps"),
        (0, "0 bps"),
    ] {
        assert_eq!(speed_text(bps), text, "{bps}");
    }
    assert_eq!((duplex_text(true), duplex_text(false)), ("Full", "Half"));
}

/// resolume-snv as read on 6.12.2026: 2.5 Gbps full holds.
#[test]
fn snv_s_link_holds() {
    assert_eq!(problems(&snv_example(), &snv_wants), []);
}

/// resolume-pp's 28.11.2026 boot: 100 Mbps half duplex, both named, in
/// that order; each alone named alone.
#[test]
fn a_slow_or_half_duplex_link_is_named() {
    let f = with_link(Some(100_000_000), Some(false));
    assert_eq!(
        problems(&f, &snv_wants),
        [slow("100 Mbps", &["2.5 Gbps"]), half()]
    );
    let f = with_link(Some(1_000_000_000), Some(true));
    assert_eq!(problems(&f, &snv_wants), [slow("1 Gbps", &["2.5 Gbps"])]);
    let f = with_link(Some(2_500_000_000), Some(false));
    assert_eq!(problems(&f, &snv_wants), [half()]);
}

/// An entry with two speeds passes either (RTL8125 / RTL8168: 2.5 or
/// 1 Gbps) and names both when slower.
#[test]
fn any_speed_the_entry_lists_holds() {
    for bps in [2_500_000_000, 1_000_000_000] {
        let f = with_link(Some(bps), Some(true));
        assert_eq!(problems(&f, &all(RTL8125)), [], "{bps}");
    }
    let f = with_link(Some(100_000_000), Some(true));
    assert_eq!(
        problems(&f, &all(RTL8125)),
        [slow("100 Mbps", &["2.5 Gbps", "1 Gbps"])]
    );
}

/// A speed or duplex WMI did not give is unreadable, named once.
#[test]
fn an_unread_link_is_unreadable_once() {
    let unread = EnvProblem::Network(NetProblem::UnreadableLink {
        nic: "Ethernet 4".to_string(),
    });
    for (speed, full) in [
        (None, None),
        (None, Some(true)),
        (Some(2_500_000_000), None),
    ] {
        let f = with_link(speed, full);
        assert_eq!(
            problems(&f, &snv_wants),
            std::slice::from_ref(&unread),
            "{speed:?} {full:?}"
        );
    }
    // Unread speed beside a half duplex: both said.
    let f = with_link(None, Some(false));
    assert_eq!(problems(&f, &snv_wants), [unread, half()]);
}

/// Not judged: no Dante leg (whatever the link), no entry, an entry naming
/// no link (the VLAN adapter `Dante70`, which is no physical adapter
/// anyway), an adapter that is not the carrier, and adapters not listed.
#[test]
fn only_the_legs_physical_carrier_with_an_entry_is_judged() {
    let bad = with_link(Some(100_000_000), Some(false));
    let no_leg = NetworkFacts {
        dante_ips: Some(Vec::new()),
        ..bad.clone()
    };
    assert_eq!(problems(&no_leg, &snv_wants), []);
    let unread_outputs = NetworkFacts {
        dante_ips: None,
        ..bad.clone()
    };
    assert_eq!(problems(&unread_outputs, &snv_wants), []);
    assert_eq!(problems(&bad, &|_| None), []);
    assert_eq!(problems(&bad, &all(VLAN)), []);
    // `Ethernet` is disabled: only `Ethernet 4` carries the leg, so a slow
    // `Ethernet` is never judged.
    let mut other = snv_example();
    other.physical.as_mut().unwrap()[1].speed = Some(10_000_000);
    assert_eq!(problems(&other, &all(RTL8156)), []);
    // Two physical adapters up: none carries it knowingly.
    let mut two_up = bad.clone();
    let second = &mut two_up.physical.as_mut().unwrap()[1];
    (second.enabled, second.up) = (true, true);
    assert_eq!(problems(&two_up, &all(RTL8156)), []);
    let unlisted = NetworkFacts {
        physical: None,
        ..bad
    };
    assert_eq!(problems(&unlisted, &all(RTL8156)), []);
}

/// A carrier that holds the address itself (a native NIC, no VLAN) is
/// judged by its own name.
#[test]
fn a_native_nic_holding_the_leg_is_judged() {
    let mut f = with_link(Some(100_000_000), Some(true));
    let ethernet4 = f.interfaces.as_ref().unwrap()[0].clone();
    assert_eq!(ethernet4.alias, "Ethernet 4");
    f.legs[0].holder = super::super::Holder::Interface(ethernet4);
    let asked = std::cell::RefCell::new(Vec::<String>::new());
    let wants = |name: &str| {
        asked.borrow_mut().push(name.to_string());
        snv_wants(name)
    };
    assert_eq!(problems(&f, &wants), [slow("100 Mbps", &["2.5 Gbps"])]);
    assert!(
        asked.borrow().iter().all(|n| n == "Ethernet 4"),
        "{asked:?}"
    );
}
