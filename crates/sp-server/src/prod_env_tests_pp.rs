//! #255 (the owner's ruling of 11.11.2026): Dante is ONE audio path and
//! several NICs + a VLAN ONE network layout, so a PC without a Dante leg
//! passes clean. resolume-pp as read on 11.11.2026 (deploy run
//! 42981086181): no Dante output and no `Dante70`; `soundgrid-pcie`
//! (Realtek PCIe, `rt640x64`) disconnected, `Ethernet 4` an RTL8156 on
//! driver 11.4.211.2022 with neither `PendingTransmits` nor
//! `TransmitBufferLen`, up (its LAN, the default route), Wi-Fi
//! disconnected, every firewall profile off. And resolume-snv's RTL8156,
//! the adapter carrying its Dante leg, still judged (dstack two-networks
//! §6); #337: a driver there that does not offer a keyword is too old.
//! #346: what the RTL8156 must hold is dstack's NIC standard's entry.

use sp_core::prod_env::EnvProblem;

use super::super::audio::Reading;
use super::super::audio::read::wired::nic_standard::embedded;
use super::super::audio::read::wired::{Rule, WiredNicFacts, WiredValue};
use super::super::network::{self, Holder, NetIf, NetworkFacts, PhysicalNic};
use super::super::{Check, EnvFacts, status_of, verdict};

/// PP's `Ethernet 4` (`PnPDeviceID`, 11.11.2026).
const PP_RTL8156: &str = r"USB\VID_0BDA&PID_8156\4F1300131B";

/// Realtek's driver the standard allows (resolume-snv, and PP since #337).
const REALTEK: (&str, &str) = ("rtucx22x64.sys", "11.19.602.2025");

/// Microsoft's inbox driver PP ran on 11.11.2026 (the standard names it bad).
const INBOX: (&str, &str) = ("rtucx21x64.sys", "11.4.211.2022");

/// The production audio facts with `Ethernet 4` an RTL8156 on `driver`,
/// every value of the standard's entry at its expected value but the two
/// transmit values, which read `value`, offered by its driver or not.
fn with_rtl8156(facts: &mut EnvFacts, value: Reading<String>, offered: bool, driver: (&str, &str)) {
    let nics = facts
        .audio
        .wired_nics
        .as_mut()
        .expect("the example lists them");
    let usb: &mut WiredNicFacts = nics
        .iter_mut()
        .find(|n| n.name.as_deref() == Some("Ethernet 4"))
        .expect("the example has Ethernet 4");
    usb.description = Some("Realtek Gaming USB 2.5GbE Family Controller".to_string());
    usb.device = Some(PP_RTL8156.to_string());
    usb.driver.hardware_id = usb.device.clone();
    usb.driver.file = Some(driver.0.to_string());
    usb.driver.version = Some(driver.1.to_string());
    usb.values.retain(|v| !matches!(v.rule, Rule::Leg(_)));
    let entry = embedded().unwrap().values_for(PP_RTL8156).unwrap();
    for v in entry {
        if usb
            .values
            .iter()
            .any(|w| w.keyword.eq_ignore_ascii_case(&v.keyword))
        {
            continue;
        }
        let transmit = ["PendingTransmits", "TransmitBufferLen"].contains(&v.keyword.as_str());
        usb.values.push(WiredValue {
            keyword: v.keyword.as_str(),
            rule: Rule::Leg(&v.want),
            value: if transmit {
                value.clone()
            } else {
                Reading::Value(v.want.expected[0].clone())
            },
            offered: offered || !transmit,
        });
    }
}

/// The values of `Ethernet 4` the status shows on a Dante leg: the
/// every-NIC ones and the standard's entry.
fn leg_count() -> usize {
    let entry = embedded().unwrap().values_for(PP_RTL8156).unwrap();
    let example = super::super::audio::read::wired::example("{G}", "x");
    let every = example.values.len();
    every
        + entry
            .iter()
            .filter(|v| {
                !example
                    .values
                    .iter()
                    .any(|w| w.keyword.eq_ignore_ascii_case(&v.keyword))
            })
            .count()
}

fn pp() -> EnvFacts {
    let nic = |index, guid: &str, alias: &str| NetIf {
        index,
        guid: guid.to_string(),
        alias: alias.to_string(),
    };
    let physical = |name: &str, up| PhysicalNic {
        name: name.to_string(),
        enabled: true,
        up,
        speed: None,
        full_duplex: None,
    };
    let mut facts = EnvFacts {
        network: NetworkFacts {
            dante_ips: Some(Vec::new()),
            bare_nics: Vec::new(),
            interfaces: Some(vec![
                nic(
                    7,
                    "{DBFC2CF4-0000-0000-0000-000000000001}",
                    "soundgrid-pcie",
                ),
                nic(12, "{0B5E0000-0000-0000-0000-000000000002}", "Ethernet 4"),
                nic(15, "{F1000000-0000-4000-8000-000000000003}", "Wi-Fi"),
            ]),
            physical: Some(vec![
                physical("soundgrid-pcie", false),
                physical("Ethernet 4", true),
                physical("Wi-Fi", false),
            ]),
            default_routes: Some(vec![12]),
            legs: Vec::new(),
            bindings: None,
            errors: Vec::new(),
        },
        ..super::production()
    };
    // As PP read it: the two values not in the registry (the driver's
    // keyword list as the check reads it: unread, so taken as offered).
    with_rtl8156(&mut facts, Reading::Absent, true, INBOX);
    facts
}

#[test]
fn pp_with_no_dante_leg_holds_whatever_its_rtl8156_lacks() {
    let facts = pp();
    assert_eq!(network::leg_carriers(&facts.network), Vec::<String>::new());
    assert_eq!(verdict(&facts).problems, Vec::<EnvProblem>::new());
    let (status, problems) = status_of(&Check::Read(facts), 1);
    assert!(status.ok, "{problems:?}");
    let wired = status.audio.wired_nics.expect("read");
    assert!(wired.iter().all(|n| n.ok == Some(true)), "{wired:?}");
    let usb = wired
        .iter()
        .find(|n| n.name.as_deref() == Some("Ethernet 4"));
    let keywords: Vec<&str> = usb
        .unwrap()
        .values
        .iter()
        .map(|v| v.keyword.as_str())
        .collect();
    assert!(!keywords.contains(&"PendingTransmits"), "{keywords:?}");
    assert!(!keywords.contains(&"TransmitBufferLen"), "{keywords:?}");
    let two = status.two_networks.expect("shown");
    assert_eq!(two.dante_ips, Some(Vec::new()));
}

/// #337: PP before its Dante leg, on the inbox driver that offers neither
/// keyword: with no leg that driver is nobody's problem.
#[test]
fn pp_s_old_rtl8156_driver_is_not_judged_with_no_leg() {
    let mut facts = pp();
    with_rtl8156(&mut facts, Reading::Absent, false, INBOX);
    assert_eq!(verdict(&facts).problems, Vec::<EnvProblem>::new());
    let (status, _) = status_of(&Check::Read(facts), 1);
    assert!(status.ok);
    let wired = status.audio.wired_nics.unwrap();
    assert!(wired.iter().all(|n| n.ok == Some(true)), "{wired:?}");
}

/// The same RTL8156 at the wrong values with no leg: still nothing.
#[test]
fn pp_s_rtl8156_at_wrong_values_is_not_judged_with_no_leg() {
    let mut facts = pp();
    with_rtl8156(&mut facts, Reading::Value("3".to_string()), true, INBOX);
    assert!(verdict(&facts).ok);
}

/// resolume-snv: its Dante leg sits on `Dante70`, a VLAN over `Ethernet 4`,
/// the one physical adapter up, which carries it.
#[test]
fn the_adapter_carrying_the_dante_leg_is_judged() {
    let mut snv = super::production();
    assert_eq!(
        network::leg_carriers(&snv.network),
        ["Dante70".to_string(), "Ethernet 4".to_string()]
    );
    with_rtl8156(&mut snv, Reading::Value("3".to_string()), true, REALTEK);
    let codes: Vec<String> = verdict(&snv)
        .problems
        .iter()
        .map(EnvProblem::code)
        .collect();
    assert_eq!(
        codes,
        [
            "wired_nic_value:PendingTransmits",
            "wired_nic_value:TransmitBufferLen"
        ]
    );
    let (status, _) = status_of(&Check::Read(snv.clone()), 1);
    let wired = status.audio.wired_nics.unwrap();
    assert_eq!(wired[1].ok, Some(false));
    assert_eq!(wired[1].values.len(), leg_count());
    // #337 / #346: the inbox driver the standard names bad is named once
    // with the adapter; under the standard's driver a keyword it does not
    // offer is named by its keyword, and one it offers that the registry
    // lacks by its value.
    let old = EnvProblem::DanteNicDriverOld {
        nic: "Ethernet 4".to_string(),
        wanted: embedded().unwrap().wanted_driver(PP_RTL8156).unwrap(),
    };
    let mut lacking = super::production();
    with_rtl8156(&mut lacking, Reading::Absent, false, REALTEK);
    let codes: Vec<String> = verdict(&lacking)
        .problems
        .iter()
        .map(EnvProblem::code)
        .collect();
    assert_eq!(
        codes,
        [
            "wired_nic_not_offered:PendingTransmits",
            "wired_nic_not_offered:TransmitBufferLen"
        ]
    );
    let mut inbox = super::production();
    with_rtl8156(&mut inbox, Reading::Absent, false, INBOX);
    assert_eq!(verdict(&inbox).problems, [old]);
    let (status, _) = status_of(&Check::Read(lacking), 1);
    assert!(!status.ok);
    assert_eq!(status.audio.wired_nics.unwrap()[1].ok, Some(false));
    let mut offered = super::production();
    with_rtl8156(&mut offered, Reading::Absent, true, REALTEK);
    let codes: Vec<String> = verdict(&offered)
        .problems
        .iter()
        .map(EnvProblem::code)
        .collect();
    assert_eq!(
        codes,
        [
            "wired_nic_value:PendingTransmits",
            "wired_nic_value:TransmitBufferLen"
        ]
    );
}

/// #346 part 2, end to end: resolume-pp's 28.11.2026 boot (dstack#425),
/// its `Ethernet 4` RTL8156 carrying the leg at 100 Mbps half duplex, is
/// named by the whole verdict after every other problem, by the adapter's
/// entry of the standard (found through its hardware id); at 2.5 Gbps full
/// it holds. With no Dante leg nothing of the link is judged.
#[test]
fn a_slow_half_duplex_link_on_the_leg_is_named() {
    let mut snv = super::production();
    with_rtl8156(&mut snv, Reading::Value("8".to_string()), true, REALTEK);
    let mut slow = snv.clone();
    let adapter = &mut slow.network.physical.as_mut().unwrap()[0];
    assert_eq!(adapter.name, "Ethernet 4");
    (adapter.speed, adapter.full_duplex) = (Some(100_000_000), Some(false));
    let problems = verdict(&slow).problems;
    let codes: Vec<String> = problems.iter().map(EnvProblem::code).collect();
    assert!(
        codes.ends_with(&[
            "dante_leg_link_slow".to_string(),
            "dante_leg_link_half_duplex".to_string()
        ]),
        "{codes:?}"
    );
    assert!(
        problems.contains(&EnvProblem::Network(
            sp_core::prod_env::network::NetProblem::LinkSlow {
                nic: "Ethernet 4".to_string(),
                speed: "100 Mbps".to_string(),
                wanted: vec!["2.5 Gbps".to_string()],
            }
        )),
        "{problems:?}"
    );
    let shown = status_of(&Check::Read(slow.clone()), 1).0;
    let links = shown.two_networks.unwrap().links.unwrap();
    assert_eq!(links[0].speed.as_deref(), Some("100 Mbps"));
    assert_eq!(links[0].full_duplex, Some(false));
    let mut no_leg = slow;
    no_leg.network.dante_ips = Some(Vec::new());
    assert!(
        !verdict(&no_leg)
            .problems
            .iter()
            .any(|p| p.code().starts_with("dante_leg_link")),
        "{:?}",
        verdict(&no_leg).problems
    );
}

/// The carriers: each leg's own interface, and behind a VLAN the one
/// physical adapter up; with two up, which one carries it is not known.
#[test]
fn the_leg_s_carriers_are_its_interface_and_the_one_adapter_up() {
    let snv = network::snv_example();
    let mut two_up = snv.clone();
    two_up.physical = Some(vec![
        PhysicalNic {
            name: "Ethernet 4".to_string(),
            enabled: true,
            up: true,
            speed: None,
            full_duplex: None,
        },
        PhysicalNic {
            name: "Ethernet".to_string(),
            enabled: true,
            up: true,
            speed: None,
            full_duplex: None,
        },
    ]);
    assert_eq!(network::leg_carriers(&two_up), ["Dante70".to_string()]);
    let mut disabled_up = two_up.clone();
    disabled_up.physical.as_mut().unwrap()[1].enabled = false;
    assert_eq!(
        network::leg_carriers(&disabled_up),
        ["Dante70".to_string(), "Ethernet 4".to_string()]
    );
    let mut nobody = snv.clone();
    nobody.legs[0].holder = Holder::Nobody;
    nobody.physical = None;
    assert_eq!(network::leg_carriers(&nobody), Vec::<String>::new());
    let unread = NetworkFacts {
        dante_ips: None,
        ..snv.clone()
    };
    assert_eq!(network::leg_carriers(&unread), Vec::<String>::new());
    let no_leg = NetworkFacts {
        dante_ips: Some(Vec::new()),
        ..snv
    };
    assert_eq!(network::leg_carriers(&no_leg), Vec::<String>::new());
}
