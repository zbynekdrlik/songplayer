//! #255: the audio profile's walk — the configuration files, the MACs, the
//! interfaces, Windows Update, MMCSS, power, one check's facts — and, on the
//! Windows CI job, the glue against Windows' own reading.

#[cfg(windows)]
use std::collections::HashMap;

#[cfg(windows)]
use sp_core::prod_env::audio::NicSetting;
use sp_core::prod_env::{EnvProblem, Unreadable};

use super::fake::*;
use super::*;
use crate::prod_env::audio::{
    AudioFacts, MmcssFacts, PowerFacts, Reading, SoundGridFacts, problems, view,
};

// ---- the configuration files, the MACs, the interfaces ----

#[test]
fn a_configuration_file_is_read_or_missing_or_says_why() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(read_file(&dir.path().join("none.json")), FileRead::Missing);
    // A directory is no file (Linux reads it and fails; Windows refuses it).
    assert!(matches!(read_file(dir.path()), FileRead::Failed(_)));
    // An open that fails for another reason than a missing file (here a
    // NUL in the name, refused on every platform) is no missing file.
    assert!(matches!(
        read_file(std::path::Path::new("prefs\0.xml")),
        FileRead::Failed(_)
    ));
    let path = dir.path().join("prefs.xml");
    std::fs::write(&path, SG_PREFERENCES).unwrap();
    assert_eq!(read_file(&path), FileRead::Text(SG_PREFERENCES.to_string()));
    let at_cap = "a".repeat(MAX_FILE_BYTES as usize);
    std::fs::write(&path, &at_cap).unwrap();
    assert_eq!(read_file(&path), FileRead::Text(at_cap));
    std::fs::write(&path, "a".repeat(MAX_FILE_BYTES as usize + 1)).unwrap();
    assert_eq!(
        read_file(&path),
        FileRead::Failed("it is larger than 262144 bytes".to_string())
    );
    assert_eq!(MAX_FILE_BYTES, 262_144);
}

#[test]
fn a_mac_is_lower_case_hex_with_no_separators() {
    for written in [
        "6c1ff773c7d9",
        "6C1FF773C7D9",
        " 6c:1f:f7:73:c7:d9 ",
        "6c-1f-f7-73-c7-d9",
        "6c1f.f773.c7d9",
    ] {
        assert_eq!(normalize_mac(written).as_deref(), Some(CX_MAC), "{written}");
    }
    for no in [
        "",
        "6c1ff773c7d",
        "6c1ff773c7d9a",
        "6c1ff773c7dz",
        "6c 1f f7 73 c7 d9",
    ] {
        assert_eq!(normalize_mac(no), None, "{no:?}");
    }
}

#[test]
fn an_interface_s_flags_and_addresses_read_as_windows_writes_them() {
    assert_eq!((IF_HARDWARE, IF_FILTER), (0x01, 0x02));
    assert_eq!(if_flags(0x00), (false, false));
    assert_eq!(if_flags(0x01), (true, false));
    assert_eq!(if_flags(0x02), (false, true));
    assert_eq!(if_flags(0x03), (true, true));
    assert_eq!(if_flags(0x05), (true, false));
    assert_eq!(if_flags(0xFC), (false, false));
    assert_eq!(mac_hex(&[0x6c, 0x1f, 0xf7, 0x73, 0xc7, 0xd9]), CX_MAC);
    assert_eq!(mac_hex(&[]), "");
    assert_eq!(
        guid_text(
            0x8c5e_7fda,
            0xe8bf,
            0x4a96,
            [0x9a, 0x85, 0xa6, 0xe2, 0x3a, 0x8c, 0x63, 0x5c]
        ),
        "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"
    );
    assert_eq!(
        guid_text(0x0a, 0x0b, 0x0c, [0, 1, 2, 3, 4, 5, 6, 7]),
        "0000000a-000b-000c-0001-020304050607"
    );
}

#[test]
fn the_adapter_with_a_mac_is_a_hardware_one_and_never_a_filter_s() {
    let rows = interfaces().unwrap();
    assert_eq!(adapter_for_mac(&rows, CX_MAC), Ok(&rows[3]));
    assert_eq!(adapter_for_mac(&rows, SG_MAC), Ok(&rows[1]));
    assert_eq!(
        adapter_for_mac(&rows, "000000000000"),
        Err(MacMiss::NoneHas)
    );
    // A virtual interface (not hardware) with the MAC is skipped.
    let virtual_one = [row("{V}", CX_MAC, false, false), rows[3].clone()];
    assert_eq!(adapter_for_mac(&virtual_one, CX_MAC), Ok(&virtual_one[1]));
    // The permanent address finds an adapter whose address was changed.
    let moved = [IfRow {
        mac: "020000000001".to_string(),
        ..rows[3].clone()
    }];
    assert_eq!(adapter_for_mac(&moved, CX_MAC), Ok(&moved[0]));
    // The current address wins over another adapter's permanent one.
    let both = [moved[0].clone(), row("{B}", CX_MAC, true, false)];
    assert_eq!(adapter_for_mac(&both, CX_MAC), Ok(&both[1]));
    let two = [rows[3].clone(), row("{B}", CX_MAC, true, false)];
    assert_eq!(adapter_for_mac(&two, CX_MAC), Err(MacMiss::Several(2)));
}

#[test]
fn a_mac_no_single_adapter_has_says_why() {
    assert_eq!(
        MacMiss::NoneHas.why("000000000000"),
        "no network adapter has the MAC 000000000000"
    );
    assert_eq!(
        MacMiss::Several(3).why(CX_MAC),
        format!("3 network adapters have the MAC {CX_MAC}")
    );
}

#[test]
fn a_file_under_an_unset_folder_says_so() {
    assert_eq!(
        read_under(None, "APPDATA", SOUNDGRID_PREFERENCES),
        FileRead::Failed("%APPDATA% is not set".to_string())
    );
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        read_under(Some(dir.path()), "APPDATA", "none.xml"),
        FileRead::Missing
    );
    std::fs::write(dir.path().join("prefs.xml"), SG_PREFERENCES).unwrap();
    assert_eq!(
        read_under(Some(dir.path()), "APPDATA", "prefs.xml"),
        FileRead::Text(SG_PREFERENCES.to_string())
    );
    assert_eq!(
        SOUNDGRID_PREFERENCES,
        r"Waves Audio\Preferences\SoundGrid.Driver.preferences"
    );
}

// ---- Windows Update, MMCSS, power ----

#[test]
fn a_policy_is_on_only_as_a_dword_of_one() {
    let mut errors = Vec::new();
    assert_eq!(policy_on(RegValue::Dword(1), "p", &mut errors), Some(true));
    for off in [
        RegValue::Dword(0),
        RegValue::Dword(2),
        RegValue::Absent,
        t("1"),
        RegValue::Multi(vec!["1".to_string()]),
        RegValue::Other(11),
    ] {
        assert_eq!(
            policy_on(off.clone(), "p", &mut errors),
            Some(false),
            "{off:?}"
        );
    }
    assert!(errors.is_empty());
    assert_eq!(policy_on(RegValue::Failed(5), "p", &mut errors), None);
    assert_eq!(errors, ["p could not be read (error 5)"]);
}

/// songs-snv, 1.1.2027: dasio keeps the MMCSS service off there, and the
/// dashboard warned for good about a value nothing reads.
#[test]
fn mmcss_switched_off_has_no_values_to_judge() {
    let problems = |start: RegValue| {
        let mut reg = pp();
        reg.set(MMCSS_PROFILE, "SystemResponsiveness", RegValue::Dword(10));
        reg.set(r"SYSTEM\CurrentControlSet\Services\MMCSS", "Start", start);
        crate::prod_env::audio::mmcss_problems(&mmcss(&reg, &mut Vec::new())).len()
    };
    assert_eq!(problems(RegValue::Dword(4)), 0, "disabled");
    for start in [RegValue::Dword(2), RegValue::Absent, RegValue::Failed(5)] {
        assert_eq!(problems(start), 1, "runs, or nobody knows");
    }
}

#[test]
fn mmcss_reads_its_values_and_says_why_one_cannot_be() {
    let mut errors = Vec::new();
    assert_eq!(
        mmcss(&pp(), &mut errors),
        MmcssFacts {
            service_off: false,
            system_responsiveness: Reading::Value(0),
            network_throttling_index: Reading::Value(u32::MAX),
            pro_audio_priority: Reading::Value(6),
            pro_audio_scheduling: v("High"),
        }
    );
    assert!(errors.is_empty());
    let mut reg = Fake::default();
    reg.set(MMCSS_PROFILE, "SystemResponsiveness", t("0"));
    reg.set(MMCSS_PROFILE, "NetworkThrottlingIndex", RegValue::Failed(5));
    reg.set(MMCSS_PRO_AUDIO, "Scheduling Category", RegValue::Dword(1));
    let mut errors = Vec::new();
    assert_eq!(
        mmcss(&reg, &mut errors),
        MmcssFacts {
            service_off: false,
            system_responsiveness: Reading::Unread,
            network_throttling_index: Reading::Unread,
            pro_audio_priority: Reading::Absent,
            pro_audio_scheduling: Reading::Unread,
        }
    );
    assert_eq!(
        errors,
        [
            "MMCSS's SystemResponsiveness is no DWORD",
            "MMCSS's NetworkThrottlingIndex could not be read (error 5)",
            "MMCSS's Pro Audio Scheduling Category is no string",
        ]
    );
    reg.set(MMCSS_PRO_AUDIO, "Scheduling Category", RegValue::Failed(2));
    reg.set(MMCSS_PRO_AUDIO, "Priority", RegValue::Multi(Vec::new()));
    let mut errors = Vec::new();
    let facts = mmcss(&reg, &mut errors);
    assert_eq!(facts.pro_audio_scheduling, Reading::Unread);
    assert_eq!(facts.pro_audio_priority, Reading::Unread);
    assert_eq!(
        errors[2..],
        [
            "MMCSS's Pro Audio Priority is no DWORD",
            "MMCSS's Pro Audio Scheduling Category could not be read (error 2)",
        ]
    );
}

#[test]
fn the_power_reads_become_facts_or_say_why() {
    let mut errors = Vec::new();
    assert_eq!(
        power_facts(&power_read(), &mut errors),
        PowerFacts {
            scheme_guid: Some("ab000000-1111-2222-3333-444455556666".to_string()),
            scheme_name: Some("Bitsum Highest Performance".to_string()),
            core_parking_min_cores: Some(100),
        }
    );
    assert!(errors.is_empty());
    let unset = PowerRead {
        name: Some("  ".to_string()),
        min_cores: Ok(None),
        ..power_read()
    };
    let facts = power_facts(&unset, &mut errors);
    assert_eq!(
        (facts.scheme_name, facts.core_parking_min_cores),
        (None, None)
    );
    assert!(errors.is_empty());
    let failed = PowerRead {
        scheme: Err(5),
        name: None,
        min_cores: Err(87),
    };
    assert_eq!(power_facts(&failed, &mut errors), PowerFacts::default());
    assert_eq!(
        errors,
        [
            "the active power scheme could not be read (error 5)",
            "the core-parking minimum could not be read (error 87)",
        ]
    );
}

// ---- one check's audio facts ----

#[test]
fn pp_s_profile_reads_as_its_facts_and_holds() {
    let facts = read_audio(
        &pp(),
        &interfaces(),
        &FileRead::Text(SG_PREFERENCES.to_string()),
        &power_read(),
    );
    assert_eq!(
        facts,
        AudioFacts {
            soundgrid: SoundGridFacts::Adapter {
                mac: SG_MAC.to_string(),
                nic: soundgrid_facts(),
            },
            no_auto_update: Some(true),
            drivers_excluded: Some(true),
            store_auto_updates_off: Some(true),
            mmcss: MmcssFacts {
                service_off: false,
                system_responsiveness: Reading::Value(0),
                network_throttling_index: Reading::Value(u32::MAX),
                pro_audio_priority: Reading::Value(6),
                pro_audio_scheduling: v("High"),
            },
            power: PowerFacts {
                scheme_guid: Some("ab000000-1111-2222-3333-444455556666".to_string()),
                scheme_name: Some("Bitsum Highest Performance".to_string()),
                core_parking_min_cores: Some(100),
            },
            wired_nics: Some(Vec::new()),
            errors: Vec::new(),
        }
    );
    assert!(problems(&facts, &[]).is_empty());
    assert_eq!(view(&facts, &[]).notes, Vec::<String>::new());
}

/// SNV: no SoundGrid (its preferences, if any, are never read for a port),
/// its USB adapter. As lane 1 read it on 13.10.2026 the
/// Windows Update driver exclusion was missing: since #255 lane 2 that is a
/// problem, and the deploy's `scripts/setup-prod-pc.ps1` sets it before
/// SongPlayer starts, after which SNV holds.
#[test]
fn snv_s_profile_fails_only_on_the_driver_exclusion_until_the_setup_sets_it() {
    let mut reg = Fake::default();
    add_cx_nic(&mut reg);
    add_policies(&mut reg);
    reg.set(
        WINDOWS_UPDATE,
        "ExcludeWUDriversInQualityUpdate",
        RegValue::Absent,
    );
    let read = |reg: &Fake| {
        read_audio(
            reg,
            &Ok(vec![row(CX_GUID, "00e04c02d461", true, false)]),
            &FileRead::Failed("%APPDATA% is not set".to_string()),
            &power_read(),
        )
    };
    let before = read(&reg);
    assert!(before.errors.is_empty(), "{:?}", before.errors);
    assert_eq!(before.soundgrid, SoundGridFacts::NotInstalled);
    assert_eq!(before.drivers_excluded, Some(false));
    assert_eq!(problems(&before, &[]), [EnvProblem::DriversNotExcluded]);
    assert_eq!(view(&before, &[]).notes.len(), 0);
    reg.set(
        WINDOWS_UPDATE,
        "ExcludeWUDriversInQualityUpdate",
        RegValue::Dword(1),
    );
    let after = read(&reg);
    assert_eq!(after.drivers_excluded, Some(true));
    assert!(problems(&after, &[]).is_empty());
    assert_eq!(view(&after, &[]).notes.len(), 0);
}

/// #333: the Store's `AutoDownload`, as PP read it on 18.11.2026 before it
/// was set (no value) and every other shape: only DWORD 2 holds.
#[test]
fn the_store_s_auto_download_holds_only_at_two() {
    let read = |value: RegValue| {
        let mut reg = Fake::default();
        add_cx_nic(&mut reg);
        add_policies(&mut reg);
        reg.set(WINDOWS_STORE, "AutoDownload", value);
        read_audio(
            &reg,
            &Ok(vec![row(CX_GUID, "00e04c02d461", true, false)]),
            &FileRead::Failed("%APPDATA% is not set".to_string()),
            &power_read(),
        )
    };
    let set = read(RegValue::Dword(2));
    assert!(set.errors.is_empty(), "{:?}", set.errors);
    assert_eq!(set.store_auto_updates_off, Some(true));
    assert!(problems(&set, &[]).is_empty());
    for value in [
        RegValue::Absent,
        RegValue::Dword(1),
        RegValue::Dword(4),
        RegValue::Text("2".to_string()),
    ] {
        let facts = read(value.clone());
        assert!(facts.errors.is_empty(), "{value:?}: {:?}", facts.errors);
        assert_eq!(facts.store_auto_updates_off, Some(false), "{value:?}");
        assert_eq!(
            problems(&facts, &[]),
            [EnvProblem::StoreAutoUpdatesOn],
            "{value:?}"
        );
    }
    let failed = read(RegValue::Failed(5));
    assert_eq!(failed.store_auto_updates_off, None);
    assert_eq!(
        failed.errors,
        ["the Microsoft Store's AutoDownload could not be read (error 5)"]
    );
    assert_eq!(
        problems(&failed, &[]),
        [EnvProblem::Unreadable(Unreadable::WindowsUpdate)]
    );
}

#[test]
fn a_profile_that_cannot_be_read_says_why_once_per_reason() {
    let mut reg = Fake::default();
    reg.subkeys_of(SOUNDGRID_SERVICE, Err(5));
    reg.set(WINDOWS_UPDATE_AU, "NoAutoUpdate", RegValue::Failed(5));
    reg.set(
        WINDOWS_UPDATE,
        "ExcludeWUDriversInQualityUpdate",
        RegValue::Failed(5),
    );
    reg.set(WINDOWS_STORE, "AutoDownload", RegValue::Failed(5));
    let facts = read_audio(
        &reg,
        &Err(87),
        &FileRead::Missing,
        &PowerRead {
            scheme: Err(2),
            name: None,
            min_cores: Err(2),
        },
    );
    assert_eq!(facts.soundgrid, SoundGridFacts::Unreadable);
    assert_eq!(facts.no_auto_update, None);
    assert_eq!(facts.drivers_excluded, None);
    assert_eq!(facts.store_auto_updates_off, None);
    assert_eq!(
        facts.errors,
        [
            "the SoundGrid Protocol's service could not be read (error 5)",
            "Windows Update's NoAutoUpdate could not be read (error 5)",
            "Windows Update's ExcludeWUDriversInQualityUpdate could not be read (error 5)",
            "the Microsoft Store's AutoDownload could not be read (error 5)",
            "the active power scheme could not be read (error 2)",
            "the core-parking minimum could not be read (error 2)",
            "the wired adapters could not be listed (error 87)",
        ]
    );
}

// ---- the Windows glue, on the Windows CI job ----

/// One reading the CI step "Read the runner's Defender, firewall, build and
/// audio profile for the glue tests" (`ci.yml`, Build (Windows)) wrote:
/// Windows' own cmdlets' answer, independent of the glue.
#[cfg(windows)]
fn expected(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| {
        panic!("{name} is set by ci.yml's step before the tests (Windows' own reading)")
    })
}

/// `name=value;…` pairs the step wrote (an empty value: none).
#[cfg(windows)]
fn pairs(text: &str) -> HashMap<String, String> {
    text.split(';')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

/// A DWORD the step wrote (PowerShell reads a DWORD as a signed Int32).
#[cfg(windows)]
fn dword(pairs: &HashMap<String, String>, name: &str) -> Reading<u32> {
    match pairs.get(name).map(String::as_str) {
        None | Some("") => Reading::Absent,
        Some(text) => Reading::Value(
            text.parse::<i64>()
                .unwrap_or_else(|_| panic!("{name} reads {text:?}")) as u32,
        ),
    }
}

/// #255: the audio glue (registry, interfaces, power API) on a real Windows
/// (the CI runner), each fact against Windows' own reading: MMCSS and
/// Windows Update by `Get-ItemProperty`, the power scheme and its
/// core-parking minimum by `powercfg`, one adapter by `Win32_NetworkAdapter`
/// (its GUID, service, MAC and connection name) and its service's
/// `Parameters\Wdf`. The runner has neither SoundGrid nor DVS. Its reads go
/// to the job's log.
#[cfg(windows)]
#[test]
fn the_audio_glue_reads_what_windows_itself_reports() {
    use std::io::Write;

    use super::super::win;

    let audio = win::read_audio();
    let _ = writeln!(
        std::io::stderr(),
        "[#255 audio profile on the runner] {audio:?}"
    );
    assert!(audio.errors.is_empty(), "{:?}", audio.errors);
    assert_eq!(audio.soundgrid, SoundGridFacts::NotInstalled);

    let mmcss = pairs(&expected("SP_ENV_EXPECT_MMCSS"));
    assert_eq!(
        audio.mmcss.system_responsiveness,
        dword(&mmcss, "SystemResponsiveness"),
        "SystemResponsiveness"
    );
    assert_eq!(
        audio.mmcss.network_throttling_index,
        dword(&mmcss, "NetworkThrottlingIndex"),
        "NetworkThrottlingIndex"
    );
    assert_eq!(
        audio.mmcss.pro_audio_priority,
        dword(&mmcss, "Priority"),
        "Pro Audio Priority"
    );
    let scheduling = match mmcss.get("SchedulingCategory").map(String::as_str) {
        None | Some("") => Reading::Absent,
        Some(text) => v(text),
    };
    assert_eq!(audio.mmcss.pro_audio_scheduling, scheduling);

    let wu = pairs(&expected("SP_ENV_EXPECT_WU"));
    let on = |name: &str| Some(wu.get(name).map(String::as_str) == Some("1"));
    assert_eq!(audio.no_auto_update, on("NoAutoUpdate"));
    assert_eq!(
        audio.drivers_excluded,
        on("ExcludeWUDriversInQualityUpdate")
    );
    // #333: the Store's policy, read by the same CI step.
    assert_eq!(
        audio.store_auto_updates_off,
        Some(wu.get("AutoDownload").map(String::as_str) == Some("2")),
        "AutoDownload"
    );

    let power = expected("SP_ENV_EXPECT_POWER");
    let (scheme, min) = power
        .split_once(';')
        .expect("SP_ENV_EXPECT_POWER is guid;min");
    assert_eq!(
        audio.power.scheme_guid.as_deref(),
        Some(scheme.trim().to_ascii_lowercase().as_str()),
        "powercfg /getactivescheme"
    );
    let min = min.trim();
    let min = (!min.is_empty()).then(|| min.parse::<u32>().expect("a percent"));
    assert_eq!(
        audio.power.core_parking_min_cores, min,
        "powercfg /qh CPMINCORES"
    );

    let line = expected("SP_ENV_EXPECT_NIC");
    let parts: Vec<&str> = line.splitn(5, ';').map(str::trim).collect();
    let [guid, service, mac, kmdf, name] = parts[..] else {
        panic!("SP_ENV_EXPECT_NIC {line:?} is guid;service;mac;kmdf;name");
    };
    let mut errors = Vec::new();
    let facts = nic(&win::WinRegistry, guid, &mut errors);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        facts.service.as_deref().map(str::to_ascii_lowercase),
        Some(service.to_ascii_lowercase()),
        "Win32_NetworkAdapter.ServiceName"
    );
    assert_eq!(facts.name.as_deref().unwrap_or(""), name, "NetConnectionID");
    let registered = matches!(facts.kmdf_library_version, Reading::Value(_));
    assert_eq!(
        registered,
        kmdf.eq_ignore_ascii_case("true"),
        "Parameters\\Wdf\\KmdfLibraryVersion"
    );
    assert_eq!(facts.settings.len(), NicSetting::ALL.len());
    let rows = win::if_table().expect("GetIfTable2");
    let mac = normalize_mac(mac).expect("Win32_NetworkAdapter.MACAddress");
    assert!(
        rows.iter()
            .any(|r| r.guid.eq_ignore_ascii_case(guid) && r.mac == mac),
        "{guid} {mac} in {rows:?}"
    );
}
