//! #346: dstack's NIC standard as the gate reads it.

use dstack::lso::DriverFacts;

use super::{Compare, DriverCheck, NicStandard, Want, embedded};

const RTL8156: &str = r"USB\VID_0BDA&PID_8156\4F13005C8C";

fn want(expected: &[&str], compare: Compare, absent_passes: bool) -> Want {
    Want {
        expected: expected.iter().map(|s| s.to_string()).collect(),
        compare,
        absent_passes,
    }
}

/// The pinned crate's file parses, and its RTL8156 entry carries dstack's
/// A/B values (#255 / #285: "Transmit URBs" 8, "Transmit Buffers" 64), the
/// values SongPlayer kept a copy of until #346.
#[test]
fn the_pinned_standard_parses_and_names_the_rtl8156s_queue() {
    let std = embedded().expect("dstack's file parses");
    let values = std.values_for(RTL8156).expect("an RTL8156 entry");
    let of = |key: &str| values.iter().find(|v| v.keyword == key).map(|v| &v.want);
    assert_eq!(
        of("PendingTransmits"),
        Some(&want(&["8"], Compare::Equals, false))
    );
    assert_eq!(
        of("TransmitBufferLen"),
        Some(&want(&["64"], Compare::Equals, false))
    );
    assert_eq!(
        of("PnPCapabilities"),
        Some(&want(&["8"], Compare::Bits, false))
    );
    assert_eq!(
        of("*InterruptModeration"),
        Some(&want(&["0"], Compare::Equals, true))
    );
}

/// Left out of the registry values: `report` values, the `low_latency`
/// profile, the negotiated link (its own list, [`NicStandard::link_for`]).
#[test]
fn report_values_another_profile_and_the_link_are_not_judged() {
    let std = embedded().unwrap();
    let rtl8156 = std.values_for(RTL8156).unwrap();
    let keys: Vec<&str> = rtl8156.iter().map(|v| v.keyword.as_str()).collect();
    for left_out in [
        "*RscIPv4",
        "*WakeOnMagicPacket",
        "link:speed",
        "link:duplex",
    ] {
        assert!(!keys.contains(&left_out), "{left_out} in {keys:?}");
    }
    let rtl8125 = std.values_for(r"PCI\VEN_10EC&DEV_8125&SUBSYS_0").unwrap();
    let keys: Vec<&str> = rtl8125.iter().map(|v| v.keyword.as_str()).collect();
    for left_out in ["*ReceiveBuffers", "*RSS", "*PriorityVlanTag"] {
        assert!(!keys.contains(&left_out), "{left_out} in {keys:?}");
    }
    assert!(keys.contains(&"ASPM"), "{keys:?}");
}

/// The negotiated link is the entry's own list (the two-network check reads
/// it from WMI): RTL8156B 2.5 Gbps full, RTL8125 / RTL8168 2.5 or 1 Gbps; an
/// entry with none (the Realtek VLAN adapter) gives an empty list, no entry
/// none.
#[test]
fn the_link_is_the_entrys_own_list() {
    let std = embedded().unwrap();
    let link = std.link_for(RTL8156).unwrap();
    let of = |key: &str| link.iter().find(|v| v.keyword == key).map(|v| &v.want);
    assert_eq!(
        of("link:speed"),
        Some(&want(&["2.5 Gbps"], Compare::Equals, false))
    );
    assert_eq!(
        of("link:duplex"),
        Some(&want(&["Full"], Compare::Equals, false))
    );
    assert_eq!(link.len(), 2, "{link:?}");
    let pci = std.link_for(r"PCI\VEN_10EC&DEV_8125&SUBSYS_0").unwrap();
    assert_eq!(
        pci.iter()
            .find(|v| v.keyword == "link:speed")
            .map(|v| &v.want),
        Some(&want(&["2.5 Gbps", "1 Gbps"], Compare::Equals, false))
    );
    assert_eq!(std.link_for("RTK_VLANMP\\0").map(<[_]>::len), Some(0));
    assert!(std.link_for(r"PCI\VEN_8086&DEV_15F3\3&1").is_none());
}

#[test]
fn an_entry_is_matched_by_its_hardware_id_prefix_in_any_case() {
    let std = embedded().unwrap();
    assert!(std.values_for(r"usb\vid_0bda&pid_8156\x").is_some());
    assert!(std.values_for(r"USB\VID_0BDA&PID_8153\000001").is_some());
    assert!(std.values_for(r"PCI\VEN_8086&DEV_15F3\3&1").is_none());
    assert_eq!(std.values_for("RTK_VLANMP\\0").map(<[_]>::len), Some(0));
}

/// The two every-NIC rules (`eee`, `every_nic`, standard version 10) are
/// the file's, in dstack's own order, each at its rule's off value; a
/// keyword the driver does not offer passes.
#[test]
fn the_every_nic_rules_are_the_files() {
    let std = embedded().unwrap();
    let keys: Vec<&str> = std.wired().iter().map(|v| v.keyword.as_str()).collect();
    let dstack = dstack::lso::standard::embedded().expect("dstack's file parses");
    let theirs: Vec<&str> = dstack.wired_windows_keywords().collect();
    assert_eq!(keys, theirs);
    for key in ["*EEE", "GreenEthernet", "*FlowControl", "*SelectiveSuspend"] {
        assert!(keys.contains(&key), "{key} in {keys:?}");
    }
    assert!(std.wired().iter().all(|v| v.want.absent_passes));
    assert!(std.wired().iter().all(|v| v.want.holds("0")));
    assert!(std.wired().iter().all(|v| !v.want.holds("1")));
    let flow = std.wired().iter().find(|v| v.keyword == "*FlowControl");
    assert_eq!(
        flow.map(|v| &v.want.expected),
        Some(&dstack.every_nic.windows.off)
    );
}

#[test]
fn equals_bits_and_contains_compare_as_the_file_says() {
    let equals = want(&["2.5 Gbps", "1 Gbps"], Compare::Equals, false);
    assert!(equals.holds(" 1 GBPS "));
    assert!(!equals.holds("100 Mbps"));
    let bits = want(&["8"], Compare::Bits, false);
    for (value, holds) in [
        ("24", true),
        ("8", true),
        ("280", true),
        ("16", false),
        ("0", false),
    ] {
        assert_eq!(bits.holds(value), holds, "{value}");
    }
    assert!(!bits.holds("on"));
    let two_bits = want(&["12"], Compare::Bits, false);
    assert!(two_bits.holds("13"));
    assert!(!two_bits.holds("8"));
    let contains = want(&["Gbps"], Compare::Contains, false);
    assert!(contains.holds("2.5 gbps"));
    assert!(!contains.holds("100 Mbps"));
}

/// A file the gate cannot read whole is an error, never "nothing to judge".
#[test]
fn a_shape_the_gate_does_not_know_is_an_error() {
    let rule = |keyword: &str| {
        format!(
            r#"{{"windows": {{"keywords": ["{keyword}"], "off": ["0"], "display_name": "x",
            "display_off": "off", "display_on": "on"}}, "linux": {{"off": ["off"]}},
            "evidence": "e"}}"#
        )
    };
    let (eee, every_nic) = (rule("*EEE"), rule("*FlowControl"));
    let file = |value: &str| {
        format!(
            r#"{{"version": 1, "eee": {eee}, "every_nic": {every_nic},
            "adapters": [{{"id": "x", "chip": "X", "os": "windows",
            "match": {{"hardware_id": ["USB\\VID_1"]}},
            "driver": {{"status": "settled", "evidence": "e"}},
            "values": [{value}]}}]}}"#
        )
    };
    let ok = NicStandard::parse(&file(r#"{"key": "A", "expected": "1"}"#)).unwrap();
    assert_eq!(ok.values_for(r"USB\VID_1\2").map(<[_]>::len), Some(1));
    let any = NicStandard::parse(&file(r#"{"key": "A", "expected": ["1", "2"]}"#)).unwrap();
    let want = &any.values_for(r"USB\VID_1\2").unwrap()[0].want;
    assert!(want.holds("2"));
    assert!(!want.holds("3"));
    for bad in [
        r#"{"key": "A", "expected": "1", "compare": "lt"}"#,
        r#"{"key": "A", "expected": "1", "absent": "skip"}"#,
        r#"{"key": "A", "expected": null}"#,
        r#"{"key": "A", "expected": []}"#,
    ] {
        let err = NicStandard::parse(&file(bad)).unwrap_err();
        assert!(err.contains("x: A"), "{bad}: {err}");
    }
    let report = r#"{"key": "A", "expected": null, "status": "report"}"#;
    let parsed = NicStandard::parse(&file(report)).unwrap();
    assert_eq!(parsed.values_for(r"USB\VID_1\2").map(<[_]>::len), Some(0));
}

fn facts(hardware_id: &str, file: &str, version: &str) -> DriverFacts {
    DriverFacts {
        hardware_id: Some(hardware_id.to_string()),
        file: Some(file.to_string()),
        version: Some(version.to_string()),
        ..DriverFacts::default()
    }
}

/// #337: PP's Dante leg ran Microsoft's inbox `rtucx21x64` 11.4.211.2022;
/// the file names it bad. #456: Realtek's 11.19 loses Dante packets under
/// load, the file wants `rtu56cx22x64` 1156.22.113.2026 or newer.
#[test]
fn the_driver_is_judged_by_the_files_rule() {
    let std = embedded().unwrap();
    assert_eq!(
        std.driver(&facts(RTL8156, "rtu56cx22x64.sys", "1156.22.113.2026")),
        DriverCheck::Holds
    );
    let wanted = std.wanted_driver(RTL8156).unwrap();
    assert!(
        wanted.contains("rtu56cx22x64.sys 1156.22.113.2026 alebo novší"),
        "{wanted}"
    );
    for (file, version) in [
        ("rtucx21x64.sys", "11.4.211.2022"),
        ("rtucx22x64.sys", "11.19.602.2025"),
        ("rtu56cx22x64.sys", "1156.21.0.0"),
        ("other.sys", "99.0"),
        ("rtu56cx22x64.sys", ""),
    ] {
        assert_eq!(
            std.driver(&facts(RTL8156, file, version)),
            DriverCheck::NotStandard {
                wanted: wanted.clone()
            },
            "{file} {version}"
        );
    }
    // A Realtek chip the file has no entry for fails; another vendor's
    // adapter is not judged.
    assert_eq!(
        std.driver(&facts(r"USB\VID_0BDA&PID_8157\1", "x.sys", "1")),
        DriverCheck::NoEntry
    );
    assert_eq!(
        std.driver(&facts(r"PCI\VEN_8086&DEV_15F3\1", "e1d.sys", "1")),
        DriverCheck::Holds
    );
    assert_eq!(std.wanted_driver(r"PCI\VEN_8086&DEV_15F3\1"), None);
}

/// The every-NIC rules (`eee`, `every_nic`) and SongPlayer's
/// `PnPCapabilities` with 0x08 are listed first and an entry's value of the
/// same keyword is then not read again: every entry must agree with them on
/// the value, or a change of the standard would go unseen. Only `absent`
/// may differ (an entry's own `fail`): the standard's `every_nic` passes a
/// keyword the driver does not offer.
#[test]
fn every_entry_agrees_with_the_every_nic_rules() {
    use super::super::PNP_CAPABILITIES;
    let std = embedded().unwrap();
    let mut compared = 0;
    for id in [
        r"USB\VID_0BDA&PID_8156\1",
        r"USB\VID_0BDA&PID_8153\1",
        r"PCI\VEN_10EC&DEV_8125&1",
        r"PCI\VEN_10EC&DEV_8168&1",
    ] {
        for v in std.values_for(id).unwrap() {
            if let Some(e) = std
                .wired()
                .iter()
                .find(|e| e.keyword.eq_ignore_ascii_case(&v.keyword))
            {
                assert_eq!(
                    (&v.want.expected, v.want.compare),
                    (&e.want.expected, e.want.compare),
                    "{id} {}",
                    v.keyword
                );
                compared += 1;
            }
            if v.keyword.eq_ignore_ascii_case(PNP_CAPABILITIES) {
                assert_eq!(v.want, want(&["8"], Compare::Bits, false), "{id}");
            }
        }
    }
    assert!(compared > 10, "{compared}");
}
