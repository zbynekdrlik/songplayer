//! #346: the adapter that carries a Dante leg against dstack's NIC standard
//! (the pinned crate's file): the matched entry's values and its driver.
//! These replace SongPlayer's own copy (`RTL8156_VALUES`, #255 / #285, and
//! #337's "keyword not offered" driver rule).

use sp_core::prod_env::EnvProblem;

use super::super::super::fake::{Fake, class_key, connection, t};
use super::super::super::{DEVICE_ENUM, RegValue, SERVICES};
use super::super::nic_standard::embedded;
use super::super::{Reading, Rule, Verdict, WiredValue, problems_besides, verdict, view_on};
use super::{GUID, dante_box, problems, read, value_problem, view};

/// resolume-snv's `Ethernet 4` (PnPDeviceID as read on 10.11.2026).
const RTL8156: &str = r"USB\VID_0BDA&PID_8156\4F13005C8C";

/// The standard's values for the RTL8156 that are not every-NIC ones.
fn leg_values() -> Vec<(&'static str, &'static str)> {
    let std = embedded().unwrap();
    let listed: Vec<&str> = read(&dante_box()).unwrap()[0]
        .values
        .iter()
        .map(|v| v.keyword)
        .collect();
    std.values_for(RTL8156)
        .unwrap()
        .iter()
        .filter(|v| !listed.iter().any(|k| k.eq_ignore_ascii_case(&v.keyword)))
        .map(|v| (v.keyword.as_str(), v.want.expected[0].as_str()))
        .collect()
}

/// The RTL8156 entry's values an every-NIC rule also names, at the
/// entry's value.
fn shared_values() -> Vec<(&'static str, &'static str)> {
    let std = embedded().unwrap();
    std.values_for(RTL8156)
        .unwrap()
        .iter()
        .filter(|v| {
            std.wired()
                .iter()
                .any(|w| w.keyword.eq_ignore_ascii_case(&v.keyword))
        })
        .map(|v| (v.keyword.as_str(), v.want.expected[0].as_str()))
        .collect()
}

/// resolume-snv's Dante NIC as the standard wants it: every value of the
/// RTL8156 entry at its expected value, Realtek's `rtu56cx22x64`
/// 1156.22.113.2026 (#456: what songs-snv runs).
fn standard_box() -> Fake {
    let mut reg = dante_box();
    let key = class_key("0014");
    reg.set(&key, "DeviceInstanceID", t(RTL8156));
    reg.set(
        &key,
        "DriverDesc",
        t("Realtek Gaming USB 2.5GbE Family Controller"),
    );
    reg.set(&key, "ProviderName", t("Realtek"));
    reg.set(&key, "DriverVersion", t("1156.22.113.2026"));
    for (keyword, expected) in leg_values() {
        reg.set(&key, keyword, t(expected));
    }
    // dstack#551: the entry's keywords an every-NIC rule also names are
    // written too (setup-prod-pc writes them, offered or not: resolume-snv
    // holds 0 for each, the 11.19 driver declaring none of them).
    for (keyword, expected) in shared_values() {
        reg.set(&key, keyword, t(expected));
    }
    reg.set(
        &format!(r"{DEVICE_ENUM}\{RTL8156}"),
        "Service",
        t("rtu56cx22x64"),
    );
    reg.set(
        &format!(r"{SERVICES}\rtu56cx22x64"),
        "ImagePath",
        t(r"\SystemRoot\System32\drivers\rtu56cx22x64.sys"),
    );
    reg
}

fn driver_old() -> EnvProblem {
    EnvProblem::DanteNicDriverOld {
        nic: "Dante".to_string(),
        wanted: embedded().unwrap().wanted_driver(RTL8156).unwrap(),
    }
}

fn offering(reg: &mut Fake, keywords: &[&str]) {
    reg.subkeys_of(
        &format!(r"{}\Ndi\Params", class_key("0014")),
        Ok(keywords.iter().map(|k| k.to_string()).collect()),
    );
}

#[test]
fn an_rtl8156_at_the_standard_holds_on_the_dante_leg() {
    let nics = read(&standard_box());
    assert_eq!(problems(&nics), []);
    let shown = view(&nics.unwrap()[0]);
    assert_eq!(shown.ok, Some(true));
    assert_eq!(shown.values.len(), 12 + leg_values().len());
    let keys: Vec<&str> = shown.values.iter().map(|v| v.keyword.as_str()).collect();
    assert!(keys.contains(&"PendingTransmits"), "{keys:?}");
    assert!(keys.contains(&"TransmitBufferLen"), "{keys:?}");
}

/// resolume-snv's `Ethernet 4` before dstack's A/B (10.11.2026): "Transmit
/// URBs" 3 / "Transmit Buffers" 18 as its driver had them; the standard
/// wants exactly 8 / 64 (0 or 128 is wrong too).
#[test]
fn an_rtl8156_value_off_the_standard_is_named_with_what_was_read() {
    for (urbs, buffers) in [("3", "18"), ("0", "128")] {
        let mut reg = standard_box();
        reg.set(&class_key("0014"), "PendingTransmits", t(urbs));
        reg.set(&class_key("0014"), "TransmitBufferLen", t(buffers));
        let nics = read(&reg);
        assert_eq!(
            problems(&nics),
            [
                value_problem("PendingTransmits", Some(urbs)),
                value_problem("TransmitBufferLen", Some(buffers)),
            ]
        );
        assert_eq!(view(&nics.unwrap()[0]).ok, Some(false));
    }
}

/// A value the standard needs that is gone is named; one it lets be absent
/// (`*InterruptModeration`, `absent: pass` on this chip) holds.
#[test]
fn a_missing_value_is_named_unless_the_standard_lets_it_be_absent() {
    let mut reg = standard_box();
    reg.set(&class_key("0014"), "PendingTransmits", RegValue::Absent);
    reg.set(&class_key("0014"), "*InterruptModeration", RegValue::Absent);
    assert_eq!(
        problems(&read(&reg)),
        [value_problem("PendingTransmits", None)]
    );
}

/// #255 (the owner, 11.11.2026; dstack two-networks §6): the entry is
/// judged only on the adapter carrying a Dante leg. Off it (PP before its
/// leg) neither its values nor its driver are a problem or shown.
#[test]
fn an_rtl8156_off_the_dante_leg_is_not_judged() {
    let mut reg = standard_box();
    reg.set(&class_key("0014"), "PendingTransmits", t("3"));
    reg.set(&class_key("0014"), "DriverVersion", t("11.4.211.2022"));
    let nics = read(&reg);
    let nic = &nics.as_ref().unwrap()[0];
    for carriers in [vec![], vec!["Ethernet 4".to_string()]] {
        assert_eq!(problems_besides(&nics, &[], &carriers), []);
        let shown = view_on(nic, &carriers);
        assert_eq!(shown.ok, Some(true));
        assert_eq!(shown.values.len(), 12, "the entry's values left out");
    }
    assert_eq!(
        problems_besides(&nics, &[], &[" dante ".to_string()]),
        [driver_old(), value_problem("PendingTransmits", Some("3"))]
    );
}

/// #337 / #346: PP's Dante leg ran Microsoft's inbox `rtucx21x64`
/// 11.4.211.2022, which the standard names bad; an older `rtucx22x64`, or
/// a service whose file is not read, is not the standard's driver either.
/// Named once for the adapter, with the driver the standard wants; a
/// keyword that driver does not offer is not named again.
#[test]
fn a_driver_the_standard_does_not_allow_is_named_once() {
    let inbox = |reg: &mut Fake| {
        reg.set(
            &format!(r"{DEVICE_ENUM}\{RTL8156}"),
            "Service",
            t("rtucx21x64"),
        );
        reg.set(
            &format!(r"{SERVICES}\rtucx21x64"),
            "ImagePath",
            RegValue::Absent,
        );
    };
    let older = |reg: &mut Fake| reg.set(&class_key("0014"), "DriverVersion", t("1156.21.1.2025"));
    let no_service = |reg: &mut Fake| {
        reg.set(
            &format!(r"{DEVICE_ENUM}\{RTL8156}"),
            "Service",
            RegValue::Absent,
        )
    };
    let changes: [fn(&mut Fake); 3] = [inbox, older, no_service];
    for change in changes {
        let mut reg = standard_box();
        change(&mut reg);
        offering(&mut reg, &["PendingReceives"]);
        let nics = read(&reg);
        assert_eq!(problems(&nics), [driver_old()]);
        assert_eq!(view(&nics.unwrap()[0]).ok, Some(false));
    }
    let wanted = embedded().unwrap().wanted_driver(RTL8156).unwrap();
    assert!(
        wanted.contains("rtu56cx22x64.sys 1156.22.113.2026"),
        "{wanted}"
    );
}

/// #346: a Realtek chip the standard has no entry for fails on a Dante leg
/// ("a Realtek adapter without an entry fails until it is measured").
#[test]
fn a_realtek_chip_the_standard_does_not_know_fails_on_the_dante_leg() {
    let mut reg = dante_box();
    reg.set(
        &class_key("0014"),
        "DeviceInstanceID",
        t(r"USB\VID_0BDA&PID_8157\1"),
    );
    let nics = read(&reg);
    assert_eq!(
        problems(&nics),
        [EnvProblem::DanteNicNoStandard {
            nic: "Dante".to_string()
        }]
    );
    assert_eq!(view(&nics.as_ref().unwrap()[0]).ok, Some(false));
    assert_eq!(problems_besides(&nics, &[], &[]), []);
}

/// #337 / #346: a keyword the standard sets that the standard's driver
/// does not offer (no `Ndi\Params` entry) is named by its keyword, never
/// as a driver to install, whatever the registry holds: a value a newer
/// driver left behind is no evidence the driver reads it. One the standard
/// lets be absent holds when not offered.
#[test]
fn a_keyword_the_driver_does_not_offer_is_named() {
    let all: Vec<&str> = leg_values().into_iter().map(|(k, _)| k).collect();
    let mut reg = standard_box();
    let without = |gone: &[&str]| -> Vec<&str> {
        all.iter().copied().filter(|k| !gone.contains(k)).collect()
    };
    offering(
        &mut reg,
        &without(&["PendingTransmits", "TransmitBufferLen"]),
    );
    let nics = read(&reg);
    let not_offered = |keyword: &str| EnvProblem::WiredNicNotOffered {
        nic: "Dante".to_string(),
        keyword: keyword.to_string(),
    };
    assert_eq!(
        problems(&nics),
        [
            not_offered("PendingTransmits"),
            not_offered("TransmitBufferLen")
        ]
    );
    let shown = view(&nics.unwrap()[0]);
    assert_eq!(shown.ok, Some(false));
    let urbs = shown
        .values
        .iter()
        .find(|v| v.keyword == "PendingTransmits");
    assert_eq!(urbs.unwrap().ok, Some(false));
    // Not offered and `absent: pass`: holds.
    offering(
        &mut reg,
        &without(&["*InterruptModeration", "*JumboPacket"]),
    );
    assert_eq!(problems(&read(&reg)), []);
    // Offered, trimmed and in any case.
    let shouted: Vec<String> = all
        .iter()
        .map(|k| format!(" {} ", k.to_uppercase()))
        .collect();
    let shouted: Vec<&str> = shouted.iter().map(String::as_str).collect();
    offering(&mut reg, &shouted);
    assert_eq!(problems(&read(&reg)), []);
}

/// #346 / dstack#551 (dstack v0.6.257, standard version 13): a keyword the
/// RTL8156B entry ALSO names (`AdvancedEEE`, `GigaLite`, …, its own
/// `absent: fail`) is judged on the leg by the every-NIC rule AND the entry,
/// and the ENTRY's absent decides an absent keyword: no value written and
/// no declared default FAILS there (dstack's checker: "absent" = nothing
/// written, hidden registry-only keywords included). A value written is
/// judged, offered or not (the 11.19 driver declares none of them and
/// resolume-snv holds 0 for each: it passes), and a driver default on
/// fails. Off the leg the entry is not judged: the every-NIC rule alone,
/// absent passes.
#[test]
fn the_entrys_absent_decides_an_every_nic_keyword_on_the_leg() {
    let all: Vec<&str> = leg_values().into_iter().map(|(k, _)| k).collect();
    let power = ["EnableExtraPowerSaving", "GigaLite", "AdvancedEEE"];
    let entry = embedded().unwrap().values_for(RTL8156).unwrap();
    for keyword in power {
        let named = entry.iter().find(|v| v.keyword == keyword);
        assert!(named.is_some_and(|v| !v.want.absent_passes), "{keyword}");
    }
    // Written, hidden (the driver declares none of them): judged, holds.
    let mut reg = standard_box();
    let declared: Vec<&str> = all.iter().copied().filter(|k| !power.contains(k)).collect();
    offering(&mut reg, &declared);
    assert_eq!(problems(&read(&reg)), []);
    // Nothing written: missing on the leg, each one.
    for keyword in power {
        reg.set(&class_key("0014"), keyword, RegValue::Absent);
    }
    assert_eq!(problems(&read(&reg)), power.map(|k| value_problem(k, None)));
    // Off the leg the every-NIC rule alone: absent passes.
    let nics = read(&reg);
    assert_eq!(problems_besides(&nics, &[], &[]), []);
    // A value written is judged; a driver default on fails.
    for keyword in power {
        reg.set(&class_key("0014"), keyword, t("0"));
    }
    reg.set(&class_key("0014"), "AdvancedEEE", t("1"));
    assert_eq!(
        problems(&read(&reg)),
        [value_problem("AdvancedEEE", Some("1"))]
    );
    reg.set(&class_key("0014"), "AdvancedEEE", t("0"));
    reg.set(&class_key("0014"), "GigaLite", RegValue::Absent);
    let params = format!(r"{}\Ndi\Params\GigaLite", class_key("0014"));
    reg.set(&params, "default", t("1"));
    assert_eq!(
        problems(&read(&reg)),
        [value_problem("GigaLite", Some("1"))]
    );
}

/// #456 (the standard's version 17): Realtek's 1156.22 has no `EEE` and no
/// `*SelectiveSuspend`, so their absence passes on the leg too; a value that
/// is written is judged.
#[test]
fn the_two_keywords_1156_22_lacks_may_be_absent_on_the_leg() {
    let mut reg = standard_box();
    for keyword in ["EEE", "*SelectiveSuspend"] {
        reg.set(&class_key("0014"), keyword, RegValue::Absent);
    }
    assert_eq!(problems(&read(&reg)), []);
    for keyword in ["EEE", "*SelectiveSuspend"] {
        reg.set(&class_key("0014"), keyword, t("1"));
        assert_eq!(problems(&read(&reg)), [value_problem(keyword, Some("1"))]);
        reg.set(&class_key("0014"), keyword, t("0"));
    }
}

/// The keyword list unread: taken as offered (a missing value is named,
/// never the driver); a value that cannot be read stays unreadable.
#[test]
fn an_unread_keyword_list_is_taken_as_offered() {
    let mut reg = standard_box();
    reg.set(&class_key("0014"), "PendingTransmits", RegValue::Absent);
    reg.subkeys_of(&format!(r"{}\Ndi\Params", class_key("0014")), Err(5));
    assert_eq!(
        problems(&read(&reg)),
        [value_problem("PendingTransmits", None)]
    );
    let want = &embedded().unwrap().values_for(RTL8156).unwrap()[0].want;
    let unread = WiredValue {
        keyword: "PendingTransmits",
        value: Reading::Unread,
        offered: false,
        rule: Rule::Leg(want),
    };
    assert_eq!(verdict(&unread, true), Verdict::Unread);
}

/// A driver fact that cannot be read leaves the leg's adapter unreadable,
/// never a wrong driver; off the leg the driver is not judged.
#[test]
fn a_driver_fact_that_cannot_be_read_is_unreadable_on_the_leg() {
    let mut reg = standard_box();
    reg.set(&class_key("0014"), "DriverVersion", RegValue::Failed(5));
    let mut errors = Vec::new();
    let nics = super::wired_nics(&reg, &Ok(vec![super::wired_row(GUID)]), &mut errors);
    assert_eq!(
        problems(&nics),
        [EnvProblem::WiredNicUnreadable {
            nic: "Dante".to_string()
        }]
    );
    assert_eq!(view(&nics.as_ref().unwrap()[0]).ok, None);
    assert!(errors[0].contains("DriverVersion"), "{errors:?}");
    assert_eq!(problems_besides(&nics, &[], &[]), []);
}

/// PP's Dante adapter names its device in the connection only.
#[test]
fn the_connection_names_the_device_when_the_class_does_not() {
    let mut reg = standard_box();
    reg.set(&class_key("0014"), "DeviceInstanceID", RegValue::Absent);
    reg.set(&connection(GUID), "PnPInstanceId", t(RTL8156));
    let nics = read(&reg);
    let nic = &nics.as_ref().unwrap()[0];
    assert_eq!(nic.device.as_deref(), Some(RTL8156));
    assert_eq!(nic.driver.hardware_id.as_deref(), Some(RTL8156));
    assert_eq!(nic.driver.file.as_deref(), Some("rtu56cx22x64.sys"));
    assert_eq!(problems(&nics), []);
}

/// With no device instance it is not known which entry applies:
/// unreadable, never fine.
#[test]
fn an_adapter_naming_no_device_is_unreadable() {
    let mut reg = standard_box();
    reg.set(&class_key("0014"), "DeviceInstanceID", RegValue::Absent);
    let mut errors = Vec::new();
    let nics = super::wired_nics(&reg, &Ok(vec![super::wired_row(GUID)]), &mut errors);
    assert_eq!(
        problems(&nics),
        [EnvProblem::WiredNicUnreadable {
            nic: "Dante".to_string()
        }]
    );
    assert_eq!(view(&nics.unwrap()[0]).ok, None);
    assert_eq!(
        errors,
        [format!(
            "the network adapter {GUID} names no device instance"
        )]
    );
}

/// #346 part 2: the setup script reads the same standard (fetched at the
/// pinned tag, `scripts/tests/test_setup_prod_pc_dstack_tag.py`) and keeps
/// no copy of it: no chip's hardware id, no transmit-queue value, no driver
/// version of its own. Its blockers carry the gate's own codes.
#[test]
fn the_setup_script_reads_the_standard_and_blocks_under_the_gates_codes() {
    let script = include_str!("../../../scripts/setup-prod-pc.ps1");
    for copy in [
        "PID_8156",
        "PendingTransmits",
        "TransmitBufferLen",
        "1156.22",
    ] {
        assert!(!script.contains(copy), "the script still names {copy}");
    }
    assert!(script.contains("docs/nic-standard.json"));
    let no_entry = EnvProblem::DanteNicNoStandard {
        nic: "Dante".to_string(),
    };
    for code in [driver_old().code(), no_entry.code()] {
        let blocker = format!("New-ProdPcBlocker '{code}' ");
        assert!(script.contains(&blocker), "{blocker}");
    }
}

/// The entry is matched by the device's first hardware id, as dstack reads
/// it: a software adapter's instance id (`ROOT\NET\0000`) is not its
/// hardware id. resolume-snv's `Dante70` is Realtek's VLAN adapter
/// (`RTK_VLANMP`, `RtVlan640.sys`), which the standard allows from
/// 10.4.1117.2020; the class key's `MatchingDeviceId` is the fallback.
#[test]
fn the_entry_is_matched_by_the_first_hardware_id() {
    let vlan = r"ROOT\NET\0000";
    let mut reg = dante_box();
    let key = class_key("0014");
    reg.set(&key, "DeviceInstanceID", t(vlan));
    reg.set(
        &key,
        "DriverDesc",
        t("Realtek Virtual Miniport Driver for Dante70"),
    );
    reg.set(&key, "DriverVersion", t("10.4.1117.2020"));
    let device = format!(r"{DEVICE_ENUM}\{vlan}");
    reg.set(
        &device,
        "HardwareID",
        RegValue::Multi(vec!["RTK_VLANMP".to_string(), String::new()]),
    );
    reg.set(&device, "Service", t("RtVlan640"));
    let nics = read(&reg);
    assert_eq!(
        nics.as_ref().unwrap()[0].driver.hardware_id.as_deref(),
        Some("RTK_VLANMP")
    );
    assert_eq!(
        nics.as_ref().unwrap()[0].driver.file.as_deref(),
        Some("RtVlan640.sys")
    );
    assert_eq!(problems(&nics), []);
    reg.set(&key, "DriverVersion", t("10.4.1000.2019"));
    let wanted = embedded().unwrap().wanted_driver("RTK_VLANMP").unwrap();
    assert_eq!(
        problems(&read(&reg)),
        [EnvProblem::DanteNicDriverOld {
            nic: "Dante".to_string(),
            wanted
        }]
    );
    // No HardwareID: the class key's MatchingDeviceId.
    reg.set(&key, "DriverVersion", t("10.4.1117.2020"));
    reg.set(&device, "HardwareID", RegValue::Absent);
    reg.set(&key, "MatchingDeviceId", t("rtk_vlanmp"));
    assert_eq!(problems(&read(&reg)), []);
    // Neither: the instance id, which no entry matches (a Realtek adapter
    // by its description, so the standard does not know it).
    reg.set(&key, "MatchingDeviceId", RegValue::Absent);
    assert_eq!(
        problems(&read(&reg)),
        [EnvProblem::DanteNicNoStandard {
            nic: "Dante".to_string()
        }]
    );
    // Only the first entry counts, as dstack's checker reads it.
    reg.set(
        &device,
        "HardwareID",
        RegValue::Multi(vec![" ".to_string(), "RTK_VLANMP".to_string()]),
    );
    assert_eq!(
        problems(&read(&reg)),
        [EnvProblem::DanteNicNoStandard {
            nic: "Dante".to_string()
        }]
    );
    // Unreadable (HardwareID, or MatchingDeviceId when that is absent, alone
    // or with another driver fact): unreadable on the leg, never a wrong
    // driver.
    let unread = [EnvProblem::WiredNicUnreadable {
        nic: "Dante".to_string(),
    }];
    reg.set(&device, "HardwareID", RegValue::Failed(5));
    assert_eq!(problems(&read(&reg)), unread);
    reg.set(&key, "DriverVersion", RegValue::Failed(5));
    assert_eq!(problems(&read(&reg)), unread);
    reg.set(&key, "DriverVersion", t("10.4.1117.2020"));
    reg.set(&device, "HardwareID", RegValue::Absent);
    reg.set(&key, "MatchingDeviceId", RegValue::Failed(5));
    assert_eq!(problems(&read(&reg)), unread);
}

/// dstack#551: on the leg a shared keyword must hold the every-NIC rule AND
/// the entry (either FAIL fails); off the leg the rule alone. The file's
/// shared values agree today, so the pin uses two wants that differ.
#[test]
fn a_shared_keyword_must_hold_both_on_the_leg() {
    use super::super::nic_standard::{Compare, Want};
    let want = |v: &str, absent_passes| -> &'static Want {
        Box::leak(Box::new(Want {
            expected: vec![v.to_string()],
            compare: Compare::Equals,
            absent_passes,
        }))
    };
    let value = |text: &str| WiredValue {
        keyword: "*EEE",
        value: Reading::Value(text.to_string()),
        offered: true,
        rule: Rule::Every(want("0", true), Some(want("1", false))),
    };
    assert_eq!(verdict(&value("0"), true), Verdict::Wrong("0".to_string()));
    assert_eq!(verdict(&value("1"), true), Verdict::Wrong("1".to_string()));
    assert_eq!(verdict(&value("0"), false), Verdict::Holds);
    let absent = WiredValue {
        value: Reading::Absent,
        ..value("0")
    };
    assert_eq!(verdict(&absent, true), Verdict::Missing);
    assert_eq!(verdict(&absent, false), Verdict::Holds);
}
