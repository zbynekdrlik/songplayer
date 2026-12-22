//! #233: the outputs' settings on the server — the strict PATCH parse (every
//! error names the entry, the id and the field, never the input), the
//! lenient stored read (a bad entry is skipped and named, the rest run).

use super::*;
use sp_core::audio_outputs::{
    AsioDest, OutputEntry, OutputType, RateChoice, VbanDest, VbanSampleFormat,
};

const FOH: &str = r#"{"id":"out-1","name":"FOH","type":"vban","enabled":true,"rate":48000,"delay_ms":0,"vban":{"host":"fohabl.lan","port":6980,"stream_name":"sp-program","format":"int24"}}"#;

fn foh() -> OutputEntry {
    let mut e = OutputEntry::vban(
        "out-1",
        "FOH",
        VbanDest {
            host: "fohabl.lan".into(),
            port: 6980,
            stream_name: "sp-program".into(),
            format: VbanSampleFormat::Int24,
        },
    );
    e.rate = RateChoice::Fixed(48_000);
    e.delay_ms = 0.0;
    e
}

#[test]
fn a_valid_list_parses_and_normalizes() {
    assert_eq!(parse_list(&format!("[{FOH}]")).unwrap(), vec![foh()]);
    assert_eq!(parse_list("[]").unwrap(), Vec::<OutputEntry>::new());
    let short = r#"[{"id":"out-2","name":"x","type":"vban","vban":{"host":"h","port":1}}]"#;
    let e = &parse_list(short).unwrap()[0];
    assert!(e.enabled);
    assert_eq!((e.rate, e.delay_ms), (RateChoice::Network, 85.0));
    let v = e.vban.as_ref().unwrap();
    assert_eq!(
        (v.stream_name.as_str(), v.format),
        ("sp-program", VbanSampleFormat::Int24)
    );
    let full = r#"[{"id":"out-3","name":"y","type":"vban","enabled":false,"rate":96000,"delay_ms":40,"vban":{"host":"h","port":2,"stream_name":"s","format":"float32"}}]"#;
    let e = &parse_list(full).unwrap()[0];
    assert!(!e.enabled);
    assert_eq!((e.rate, e.delay_ms), (RateChoice::Fixed(96_000), 40.0));
    let v = e.vban.as_ref().unwrap();
    assert_eq!(
        (v.stream_name.as_str(), v.format),
        ("s", VbanSampleFormat::Float32)
    );
}

#[test]
fn each_type_error_names_the_entry_and_the_field_never_the_value() {
    let cases = [
        (
            r#"[{"id":"out-1","name":"a","type":"vban","vban":{"host":"h","port":"secret-ish-text"}}]"#,
            "entry 1 (id out-1): vban.port has the wrong type",
        ),
        (
            r#"[{"id":"out-1","name":"a","type":"vban","vban":{"host":"h","port":70000}}]"#,
            "entry 1 (id out-1): vban.port has the wrong type",
        ),
        (
            r#"[{"id":"out-1","name":"a","type":"vban"}]"#,
            "entry 1 (id out-1): vban is missing",
        ),
        (
            r#"[{"id":"out-1","name":"a","type":"vban","vban":"secret-ish-text"}]"#,
            "entry 1 (id out-1): vban is not a JSON object",
        ),
        (
            r#"[{"id":"out-1","name":"a","type":"vban","vban":{"port":1}}]"#,
            "entry 1 (id out-1): vban.host is missing",
        ),
        (
            r#"[{"id":"out-1","name":"a","type":"midi","vban":{"host":"h","port":1}}]"#,
            "entry 1 (id out-1): type must be vban, asio or dante",
        ),
        (
            r#"[{"id":"out-1","name":"a","vban":{"host":"h","port":1}}]"#,
            "entry 1 (id out-1): type is missing",
        ),
        (
            r#"[{"id":"out-1","type":"vban","vban":{"host":"h","port":1}}]"#,
            "entry 1 (id out-1): name is missing",
        ),
        (r#"[{"name":"a","type":"vban"}]"#, "entry 1: id is missing"),
        (r#"[{"id":7}]"#, "entry 1: id has the wrong type"),
        (
            r#"[{"id":"out-1","name":"a","type":"vban","rate":"fast","vban":{"host":"h","port":1}}]"#,
            "entry 1 (id out-1): rate has the wrong type",
        ),
        (
            r#"[{"id":"out-1","name":"a","type":"vban","delay_ms":-5,"vban":{"host":"h","port":1}}]"#,
            "entry 1 (id out-1): delay_ms must be a number from 0 to 2500 ms",
        ),
        (
            r#"[{"id":"out-1","name":"a","type":"vban","delay_ms":2500.001,"vban":{"host":"h","port":1}}]"#,
            "entry 1 (id out-1): delay_ms must be a number from 0 to 2500 ms",
        ),
        (
            r#"[{"id":"out-1","name":"a","type":"vban","delay_ms":"66","vban":{"host":"h","port":1}}]"#,
            "entry 1 (id out-1): delay_ms has the wrong type",
        ),
        (
            r#"[{"id":"out-1","name":"a","type":"vban","vban":{"host":"h","port":1,"format":"int8"}}]"#,
            "entry 1 (id out-1): vban.format must be int16, int24 or float32",
        ),
        (
            r#"[{"id":"out-1","name":"a","type":"vban","vban":{"host":"h","port":1,"stream_name":7}}]"#,
            "entry 1 (id out-1): vban.stream_name has the wrong type",
        ),
        (
            r#"[{"id":"out-1","name":"a","type":"vban","enabled":"yes","vban":{"host":"h","port":1}}]"#,
            "entry 1 (id out-1): enabled has the wrong type",
        ),
        (r#"[1]"#, "entry 1 is not a JSON object"),
        (
            r#"[{"id":"Secret-Ish\u0000","name":"a","type":"x"}]"#,
            "entry 1 (id ?ecret-?sh?): type must be vban, asio or dante",
        ),
    ];
    for (input, want) in cases {
        let err = parse_list(input).unwrap_err();
        assert!(!err.contains("secret-ish"), "no echo of the input: {err}");
        assert_eq!(err, want, "{input}");
    }
}

#[test]
fn not_a_list_gives_line_and_column_only() {
    let err = parse_list("{\"a\":1}").unwrap_err();
    assert_eq!(
        err,
        "audio_outputs_stamp is not a JSON list (line 1, column 0)"
    );
    let err = parse_list("[\n{\"id\":\"out-1\"},\n secret-ish]").unwrap_err();
    assert!(
        err.starts_with("audio_outputs_stamp is not a JSON list (line 3, column "),
        "{err}"
    );
    assert!(!err.contains("secret-ish"));
}

#[test]
fn a_value_error_comes_from_the_shared_validation() {
    let input = r#"[{"id":"out-1","name":"a","type":"vban","vban":{"host":"h","port":0}}]"#;
    assert_eq!(
        parse_list(input).unwrap_err(),
        "entry 1 (id out-1): vban.port must be 1-65535"
    );
    let dup = format!("[{FOH},{FOH}]");
    assert_eq!(
        parse_list(&dup).unwrap_err(),
        "entry 2 (id out-1): id is used by an earlier entry"
    );
}

#[test]
fn a_stored_entry_this_version_cannot_read_is_skipped_and_the_rest_run() {
    let raw = format!(
        r#"[{FOH},{{"id":"out-2","name":"AES67","type":"aes67"}},{FOH},{{"id":"out-4","name":"x","type":"vban","vban":{{"host":"","port":1}}}}]"#
    );
    let stored = parse_stored(Some(&raw));
    assert_eq!(stored.entries, vec![foh()]);
    assert_eq!(
        stored.problems,
        vec![
            "entry 2 (id out-2): type must be vban, asio or dante".to_string(),
            "entry 3 (id out-1): id is used by an earlier entry".to_string(),
            "entry 4 (id out-4): vban.host is empty".to_string(),
        ]
    );
}

#[test]
fn a_stored_value_that_is_not_a_list_is_flagged_and_named() {
    let stored = parse_stored(Some("not json"));
    assert!(stored.entries.is_empty());
    assert!(stored.not_a_list, "the task changes nothing on it");
    assert_eq!(stored.problems.len(), 1);
    assert!(stored.problems[0].starts_with("audio_outputs_stamp is not a JSON list"));
    assert!(parse_stored(Some(r#"{"a":1}"#)).not_a_list);
    assert!(!parse_stored(Some(&format!("[{FOH}]"))).not_a_list);
    assert_eq!(parse_stored(None), Stored::default());
    assert_eq!(parse_stored(Some("  ")), Stored::default());
    assert_eq!(parse_stored(Some(" [] ")), Stored::default());
}

#[test]
fn the_stored_read_keeps_the_count_limits() {
    let entries: Vec<String> = (1..=10)
        .map(|n| {
            format!(r#"{{"id":"out-{n}","name":"v","type":"vban","vban":{{"host":"h","port":1}}}}"#)
        })
        .collect();
    let stored = parse_stored(Some(&format!("[{}]", entries.join(","))));
    assert_eq!(stored.entries.len(), 8, "the first 8 VBAN entries run");
    assert_eq!(stored.entries[7].id, "out-8");
    assert_eq!(
        stored.problems,
        vec![
            "entry 9 (id out-9): over the 8 vban entries".to_string(),
            "entry 10 (id out-10): over the 8 vban entries".to_string(),
        ]
    );
}

#[test]
fn the_patch_check_normalizes_the_list_and_the_rate() {
    assert_eq!(
        checked("audio_outputs_stamp", &format!("[ {FOH} ]")).unwrap(),
        format!("[{FOH}]")
    );
    assert_eq!(checked("audio_outputs_stamp", "  ").unwrap(), "[]");
    assert_eq!(
        checked("audio_outputs_stamp", r#"[{"id":"out-1"}]"#).unwrap_err(),
        "entry 1 (id out-1): type is missing"
    );
    assert_eq!(checked("audio_network_rate", " 96000 ").unwrap(), "96000");
    assert_eq!(checked("audio_network_rate", "44100").unwrap(), "44100");
    for bad in ["32000", "96k", "", "-1"] {
        assert_eq!(
            checked("audio_network_rate", bad).unwrap_err(),
            "audio_network_rate must be one of 44100, 48000, 88200, 96000, 192000"
        );
    }
    assert_eq!(
        checked("gemini_model", "x").unwrap(),
        "x",
        "other keys pass"
    );
    assert_eq!(rates_text(), "44100, 48000, 88200, 96000, 192000");
}

#[tokio::test]
async fn load_reads_the_list_leniently_and_the_network_rate() {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    assert_eq!(
        load(&pool).await.unwrap(),
        OutputsSettings {
            entries: vec![],
            network_rate: 48_000,
            problems: vec![],
            not_a_list: false,
        }
    );
    let raw = format!(r#"[{FOH},{{"id":"out-2","name":"x","type":"asio"}}]"#);
    crate::db::models::set_setting(&pool, "audio_outputs", &raw)
        .await
        .unwrap();
    crate::db::models::set_setting(&pool, "audio_network_rate", "96000")
        .await
        .unwrap();
    assert_eq!(
        load(&pool).await.unwrap(),
        OutputsSettings {
            // Not moved to the stamp yet (`audio_out_seed.rs`): read as moved.
            entries: vec![OutputEntry {
                delay_ms: 66.667,
                ..foh()
            }],
            network_rate: 96_000,
            problems: vec!["entry 2 (id out-2): asio is missing".to_string()],
            not_a_list: false,
        }
    );
}

// #233 lane 3: ASIO entries.

fn dvs(id: &str, driver: &str) -> String {
    format!(
        r#"{{"id":"{id}","name":"DVS","type":"asio","asio":{{"driver":"{driver}","channels":[0,1]}}}}"#
    )
}

#[test]
fn an_asio_entry_parses_and_a_bad_one_names_its_field() {
    let ok = r#"[{"id":"out-3","name":"DVS","type":"asio","delay_ms":20,"asio":{"driver":"Dante Virtual Soundcard (x64)","channels":[2,3]}}]"#;
    let e = &parse_list(ok).unwrap()[0];
    assert_eq!(
        (e.kind, e.enabled, e.rate, e.delay_ms),
        (OutputType::Asio, true, RateChoice::Network, 20.0)
    );
    assert_eq!(e.vban, None);
    assert_eq!(
        e.asio.as_ref().unwrap(),
        &AsioDest {
            driver: "Dante Virtual Soundcard (x64)".into(),
            channels: [2, 3],
            loop_check: false,
        }
    );
    let cases = [
        (
            r#"[{"id":"out-3","name":"DVS","type":"asio","asio":{"driver":"d","channels":[0,1,2]}}]"#,
            "entry 1 (id out-3): asio.channels has the wrong type",
        ),
        (
            r#"[{"id":"out-3","name":"DVS","type":"asio","asio":{"driver":"d","channels":[-1,1]}}]"#,
            "entry 1 (id out-3): asio.channels has the wrong type",
        ),
        (
            r#"[{"id":"out-3","name":"DVS","type":"asio"}]"#,
            "entry 1 (id out-3): asio is missing",
        ),
        (
            r#"[{"id":"out-3","name":"DVS","type":"asio","asio":{"channels":[0,1]}}]"#,
            "entry 1 (id out-3): asio.driver is missing",
        ),
        (
            r#"[{"id":"out-3","name":"DVS","type":"asio","asio":{"driver":"d"}}]"#,
            "entry 1 (id out-3): asio.channels is missing",
        ),
        (
            r#"[{"id":"out-3","name":"DVS","type":"asio","asio":"secret-ish"}]"#,
            "entry 1 (id out-3): asio is not a JSON object",
        ),
        (
            r#"[{"id":"out-3","name":"DVS","type":"asio","asio":{"driver":"d","channels":[4,4]}}]"#,
            "entry 1 (id out-3): asio.channels must name two different channels",
        ),
    ];
    for (input, want) in cases {
        let err = parse_list(input).unwrap_err();
        assert!(!err.contains("secret-ish"), "no echo of the input: {err}");
        assert_eq!(err, want, "{input}");
    }
}

/// #233 (the SoundGrid loop check): `asio.loop_check` is a bool, off when
/// absent, and stored normalized — written only when on, so a list stored
/// before it reads and writes back unchanged.
#[test]
fn the_loop_check_parses_and_a_bad_one_names_its_field() {
    let on = r#"[{"id":"out-2","name":"SG","type":"asio","asio":{"driver":"Waves SoundGrid","channels":[0,1],"loop_check":true}}]"#;
    let e = &parse_list(on).unwrap()[0];
    assert!(e.asio.as_ref().unwrap().loop_check);
    let stored = checked("audio_outputs_stamp", on).unwrap();
    assert!(stored.contains(r#""loop_check":true"#), "{stored}");
    let absent = format!("[{}]", dvs("out-2", "Waves SoundGrid"));
    assert!(
        !parse_list(&absent).unwrap()[0]
            .asio
            .as_ref()
            .unwrap()
            .loop_check
    );
    let off = r#"[{"id":"out-2","name":"SG","type":"asio","asio":{"driver":"d","channels":[0,1],"loop_check":false}}]"#;
    assert!(
        !parse_list(off).unwrap()[0]
            .asio
            .as_ref()
            .unwrap()
            .loop_check
    );
    assert!(
        !checked("audio_outputs_stamp", off)
            .unwrap()
            .contains("loop_check")
    );
    let bad = r#"[{"id":"out-2","name":"SG","type":"asio","asio":{"driver":"d","channels":[0,1],"loop_check":"yes-ish"}}]"#;
    let err = parse_list(bad).unwrap_err();
    assert_eq!(
        err,
        "entry 1 (id out-2): asio.loop_check has the wrong type"
    );
    // The stored read keeps it too (the outputs task runs what is stored).
    assert!(
        parse_stored(Some(on)).entries[0]
            .asio
            .as_ref()
            .unwrap()
            .loop_check
    );
}

#[test]
fn each_type_reads_only_its_own_block() {
    let vban_with_asio = r#"[{"id":"out-1","name":"a","type":"vban","vban":{"host":"h","port":1},"asio":{"driver":"d","channels":[0,1]}}]"#;
    let e = &parse_list(vban_with_asio).unwrap()[0];
    assert_eq!(
        (e.kind, e.asio.is_none(), e.vban.is_some()),
        (OutputType::Vban, true, true)
    );
    let asio_with_vban = r#"[{"id":"out-1","name":"a","type":"asio","vban":{"host":"h","port":1},"asio":{"driver":"d","channels":[0,1]}}]"#;
    let e = &parse_list(asio_with_vban).unwrap()[0];
    assert_eq!(
        (e.kind, e.asio.is_some(), e.vban.is_none()),
        (OutputType::Asio, true, true)
    );
    assert_eq!(
        checked("audio_outputs_stamp", asio_with_vban).unwrap(),
        r#"[{"id":"out-1","name":"a","type":"asio","enabled":true,"rate":"network","delay_ms":85,"asio":{"driver":"d","channels":[0,1]}}]"#,
        "stored normalized, the other type's block dropped"
    );
}

#[test]
fn a_patch_with_one_driver_twice_is_refused() {
    let raw = format!("[{},{}]", dvs("out-1", "DVS"), dvs("out-2", "DVS"));
    assert_eq!(
        parse_list(&raw).unwrap_err(),
        "entry 2 (id out-2): asio.driver is already used by an earlier ASIO entry (a driver takes one client)"
    );
}

#[test]
fn the_stored_read_keeps_one_asio_entry_per_driver_and_four_at_most() {
    let entries = [
        dvs("out-1", "d1"),
        dvs("out-2", "d1"),
        dvs("out-3", "d2"),
        dvs("out-4", "d3"),
        dvs("out-5", "d4"),
        dvs("out-6", "d5"),
        FOH.to_string(),
    ];
    let stored = parse_stored(Some(&format!("[{}]", entries.join(","))));
    let ids: Vec<&str> = stored.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, vec!["out-1", "out-3", "out-4", "out-5"]);
    assert_eq!(
        stored.problems,
        vec![
            "entry 2 (id out-2): asio.driver is already used by an earlier ASIO entry (a driver takes one client)".to_string(),
            "entry 6 (id out-6): over the 4 asio entries".to_string(),
            "entry 7 (id out-1): id is used by an earlier entry".to_string(),
        ]
    );
}

#[test]
fn a_dante_entry_reads_its_own_block() {
    let raw = r#"[{"id":"out-1","name":"Dante","type":"dante","enabled":false,
        "dante":{"device":"SongPlayer","ip":"10.77.9.210"}}]"#;
    let entries = parse_list(raw).unwrap();
    assert_eq!(entries[0].kind, OutputType::Dante);
    assert!(!entries[0].enabled);
    assert_eq!(entries[0].dante.as_ref().unwrap().device, "SongPlayer");
    assert_eq!(entries[0].dante.as_ref().unwrap().ip, "10.77.9.210");
}

#[test]
fn a_dante_block_refuses_a_missing_field_and_a_bad_address() {
    let missing = r#"[{"id":"out-1","name":"D","type":"dante","dante":{"device":"SongPlayer"}}]"#;
    assert!(
        parse_list(missing)
            .unwrap_err()
            .contains("dante.ip is missing")
    );
    let bad = r#"[{"id":"out-1","name":"D","type":"dante",
        "dante":{"device":"SongPlayer","ip":"nowhere"}}]"#;
    assert!(parse_list(bad).unwrap_err().contains("dante.ip"));
}

/// #382: a Dante block may name the network adapter; the address beside it
/// is then optional, and a blank name is no name.
#[test]
fn a_dante_block_reads_the_adapters_name() {
    let list =
        |dante: &str| format!(r#"[{{"id":"out-4","name":"D","type":"dante","dante":{dante}}}]"#);
    let one = |dante: &str| {
        let dest = parse_list(&list(dante)).unwrap()[0].dante.clone().unwrap();
        (dest.nic, dest.ip)
    };
    assert_eq!(
        one(r#"{"device":"sp","nic":" Dante70 "}"#),
        (Some("Dante70".to_string()), String::new())
    );
    assert_eq!(
        one(r#"{"device":"sp","nic":"Dante70","ip":"10.77.7.21"}"#),
        (Some("Dante70".to_string()), "10.77.7.21".to_string())
    );
    assert_eq!(
        one(r#"{"device":"sp","nic":"  ","ip":"10.77.7.21"}"#),
        (None, "10.77.7.21".to_string())
    );
    let wrong = parse_list(&list(r#"{"device":"sp","nic":7,"ip":"10.77.7.21"}"#)).unwrap_err();
    assert!(wrong.contains("dante.nic has the wrong type"), "{wrong}");
    let neither = parse_list(&list(r#"{"device":"sp","nic":" "}"#)).unwrap_err();
    assert!(neither.contains("dante.ip is missing"), "{neither}");
}

/// #382: resolume-snv's stored list from before the adapter's name goes
/// through a settings PATCH and the outputs task's read as it is, no key
/// added.
#[test]
fn a_list_stored_with_only_an_address_is_normalized_to_itself() {
    let stored = concat!(
        r#"[{"id":"out-4","name":"Dante","type":"dante","enabled":true,"rate":"network","#,
        r#""delay_ms":0,"dante":{"device":"songplayer-snv","ip":"10.77.7.21"}}]"#
    );
    assert_eq!(checked(SETTING_AUDIO_OUTPUTS, stored).unwrap(), stored);
    let read = parse_stored(Some(stored));
    assert_eq!(read.problems, Vec::<String>::new());
    let dest = read.entries[0].dante.clone().unwrap();
    assert_eq!((dest.ip.as_str(), dest.nic), ("10.77.7.21", None));
}

/// #289 step 4: a delay takes fractions; the flag of an entry whose card is
/// not known yet survives a write of the whole list.
#[test]
fn a_fractional_delay_and_the_old_delays_flag_are_stored_as_sent() {
    let list = r#"[{"id":"out-4","name":"D","type":"dante","enabled":true,"rate":"network","delay_ms":84.312,"dante":{"device":"songplayer-snv","ip":"10.77.7.107"}}]"#;
    assert_eq!(checked("audio_outputs_stamp", list).unwrap(), list);
    let old = list.replace("84.312", "25,\"hand_off_delay\":true");
    assert!(parse_list(&old).unwrap()[0].hand_off_delay);
    assert_eq!(checked("audio_outputs_stamp", &old).unwrap(), old);
}

/// #334: a Dante entry's own network latency: optional, 6 to 100 ms.
#[test]
fn a_dante_entrys_latency_is_optional_and_bounded() {
    let with = |latency: &str| {
        format!(
            r#"[{{"id":"out-4","name":"D","type":"dante","enabled":true,"rate":"network","delay_ms":85,"dante":{{"device":"songplayer-pp","ip":"10.77.7.107"{latency}}}}}]"#
        )
    };
    let latency = |list: &str| parse_list(list).map(|l| l[0].dante.clone().unwrap().latency_ms);
    assert_eq!(latency(&with("")), Ok(None));
    let list = with(r#","latency_ms":25"#);
    assert_eq!(latency(&list), Ok(Some(25)));
    assert_eq!(checked("audio_outputs_stamp", &list).unwrap(), list);
    for bad in ["5", "101"] {
        let err = latency(&with(&format!(r#","latency_ms":{bad}"#))).unwrap_err();
        assert!(err.contains("dante.latency_ms must be"), "{err}");
    }
    let err = latency(&with(r#","latency_ms":"25""#)).unwrap_err();
    assert_eq!(
        err,
        "entry 1 (id out-4): dante.latency_ms has the wrong type"
    );
}
