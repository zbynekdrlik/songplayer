//! #285: a Dante output's chips and reasons.

use super::*;
use crate::asio_resampling::LastFault;

fn figures() -> AsioFigures {
    AsioFigures {
        latency_ms: 76.5,
        underruns: 2,
        late_blocks: 0,
        hard_recentres: 1,
        driver_rate: 48_000,
        rate_ppm: 1.5,
        locked: true,
        ppm: -0.5,
        offset_ms: 0.0,
        slew_eta_s: None,
        last_fault: Some(LastFault {
            cause: "deficit".into(),
            ms: 2.0,
            lateness_ms: 1.0,
            ago_s: 5.0,
        }),
        resyncs: 1,
    }
}

fn dante() -> DanteFigures {
    DanteFigures {
        clock_ready: true,
        live_flows: 1,
        late_bins: vec![10, 0, 0, 0, 0, 0],
        late_max_us: 1_240,
        send_max_us: 80,
        ..DanteFigures::default()
    }
}

fn text_of(chips: &[Chip], key: &str) -> String {
    chips
        .iter()
        .find(|c| c.key == key)
        .map(|c| c.text.clone())
        .unwrap_or_default()
}

#[test]
fn no_chip_of_a_dante_output_speaks_of_a_card_or_a_driver() {
    let f = figures();
    let chips = [
        dante_state_chips("beží", &f, Some(&dante())),
        dante_resampling_chips(&f, 96_000),
    ]
    .concat();
    assert!(chips.len() >= 10);
    for c in chips {
        let all = format!("{} {}", c.text, c.title.unwrap_or_default());
        for word in ["kart", "Kart", "ovládač", "Ovládač", "ASIO"] {
            assert!(!all.contains(word), "{word} in {all}");
        }
    }
}

#[test]
fn the_conversion_names_the_network_rate_the_device_converts_to() {
    let chips = dante_resampling_chips(&figures(), 96_000);
    let c = chips.iter().find(|c| c.key == "asio-conversion").unwrap();
    assert_eq!(c.text, "48 → 96 kHz (prevádza zariadenie Dante)");
    assert_eq!(c.title.as_deref(), Some(CONVERSION_TIP));
    assert_eq!(chips[0].key, "asio-conversion", "the chip keeps its place");
    assert_eq!(
        text_of(
            &dante_resampling_chips(&figures(), 44_100),
            "asio-conversion"
        ),
        "48 → 44,1 kHz (prevádza zariadenie Dante)"
    );
    // The worker's own rate (always the program's for a Dante output) does
    // not name the conversion: the device's network rate does.
    let at_96 = AsioFigures {
        driver_rate: 96_000,
        ..figures()
    };
    assert_eq!(
        text_of(&dante_resampling_chips(&at_96, 48_000), "asio-conversion"),
        "48 kHz bez prevodu"
    );
    let at_48 = dante_resampling_chips(&figures(), 48_000);
    let c = at_48.iter().find(|c| c.key == "asio-conversion").unwrap();
    assert_eq!(c.text, "48 kHz bez prevodu");
    // A network at the program's rate converts nothing: the tooltip says so.
    assert_eq!(c.title.as_deref(), Some(NO_CONVERSION_TIP));
}

#[test]
fn only_the_conversion_chip_changes_with_the_network_rate() {
    let at_48 = dante_resampling_chips(&figures(), 48_000);
    let at_96 = dante_resampling_chips(&figures(), 96_000);
    assert_eq!(at_48.len(), at_96.len());
    for (a, b) in at_48.iter().zip(&at_96) {
        assert_eq!(a.key, b.key);
        if a.key != "asio-conversion" {
            assert_eq!(a, b);
        }
    }
    assert_eq!(
        text_of(&at_96, "asio-correction"),
        "korekcia −0,5 ppm (uberá vzorky)"
    );
}

#[test]
fn the_card_line_names_the_network() {
    let chips = dante_resampling_chips(&figures(), 96_000);
    assert_eq!(
        text_of(&chips, "asio-card"),
        "sieť Dante +1,5 ppm voči MediaPlayeru (odhad zamknutý)"
    );
    let measuring = AsioFigures {
        locked: false,
        ..figures()
    };
    assert_eq!(
        text_of(&dante_resampling_chips(&measuring, 96_000), "asio-card"),
        "sieť Dante voči MediaPlayeru: odhad sa ešte meria"
    );
}

#[test]
fn the_state_line_adds_the_clock_the_flows_and_the_lateness() {
    let chips = dante_state_chips("beží", &figures(), Some(&dante()));
    assert_eq!(text_of(&chips, "dante-clock"), "hodiny Dante v poriadku");
    assert_eq!(text_of(&chips, "dante-flows"), "prúdy 1");
    assert_eq!(
        text_of(&chips, "dante-late"),
        "paket neskoro max +1,2 ms · odoslanie max +0,1 ms"
    );
    let waiting = DanteFigures {
        clock_ready: false,
        ..dante()
    };
    let chips = dante_state_chips("beží", &figures(), Some(&waiting));
    assert_eq!(text_of(&chips, "dante-clock"), "čaká na hodiny Dante");
}

/// #424: a device announced as `… (2)` gets no sound to its receivers.
#[test]
fn a_changed_name_shows_once_for_all_its_records() {
    let clean = dante_state_chips("beží", &figures(), Some(&dante()));
    assert!(clean.iter().all(|c| c.key != "dante-name"));
    let d = DanteFigures {
        mdns_renamed: [
            "songplayer-snv (2).local.",
            "songplayer-snv (2)._netaudio-arc._udp.local.",
            "01@songplayer-snv (2)._netaudio-chan._udp.local.",
        ]
        .map(String::from)
        .to_vec(),
        ..dante()
    };
    let chips = dante_state_chips("beží", &figures(), Some(&d));
    assert_eq!(
        text_of(&chips, "dante-name"),
        "v sieti ako „songplayer-snv (2)“"
    );
}

#[test]
fn the_pump_shows_only_once_it_slipped() {
    let clean = dante_state_chips("beží", &figures(), Some(&dante()));
    assert!(clean.iter().all(|c| c.key != "dante-pump"));
    for (late, missed, over) in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
        let d = DanteFigures {
            pump_late: late,
            pump_missed: missed,
            pump_overruns: over,
            ..dante()
        };
        let chips = dante_state_chips("beží", &figures(), Some(&d));
        assert_eq!(
            text_of(&chips, "dante-pump"),
            format!("bloky: neskoro {late} · vynechané {missed} · nestihnuté {over}")
        );
    }
}

/// #411: packets the stack refused after their retries are lost audio;
/// the chip names them only once there are any.
#[test]
fn lost_packets_show_only_once_there_are_any() {
    let clean = dante_state_chips("beží", &figures(), Some(&dante()));
    assert!(clean.iter().all(|c| c.key != "dante-lost"));
    let d = DanteFigures {
        tx_send_errors: 912,
        ..dante()
    };
    let chips = dante_state_chips("beží", &figures(), Some(&d));
    assert_eq!(text_of(&chips, "dante-lost"), "stratené pakety 912");
}

#[test]
fn with_no_answer_from_the_stack_the_line_claims_nothing_of_it() {
    let chips = dante_state_chips("beží", &figures(), None);
    assert!(chips.iter().all(|c| !c.key.starts_with("dante-")));
}

#[test]
fn every_reason_says_dante_and_an_unknown_code_reads_as_such() {
    for code in [
        "refused",
        "failed",
        "reset",
        "rate_changed",
        "clock_lost",
        "stalled",
        "held",
        "parked",
        "no_clock",
        "clock_off_rate",
    ] {
        let text = dante_reason_sk(code);
        assert!(text.contains("Dante"), "{code}: {text}");
        assert!(!text.contains("ovládač"), "{code}: {text}");
    }
    assert_eq!(dante_reason_sk("later_version"), "neznámy dôvod");
}

/// #431: the output follows the network's clock itself, so a stopped dsync is
/// not why it has none.
#[test]
fn a_missing_clock_is_looked_for_in_the_network() {
    let text = dante_reason_sk("no_clock");
    assert!(text.contains("PTP"), "{text}");
    assert!(!text.contains("dsync"), "{text}");
}

#[test]
fn a_waiting_output_reads_its_reason_and_next_try() {
    assert_eq!(
        dante_waiting_text("čaká", Some("failed"), Some(10.0)),
        "čaká · chyba zariadenia Dante · ďalší pokus o 10 s"
    );
    assert_eq!(dante_waiting_text("čaká", None, None), "čaká");
}

#[test]
fn a_parked_device_shows_no_next_try() {
    assert_eq!(
        dante_waiting_text("čaká", Some("parked"), Some(10.0)),
        "čaká · zariadenie Dante zamrzlo — pomôže len reštart MediaPlayera"
    );
}

#[test]
fn the_figures_read_with_any_field_missing() {
    let read: DanteFigures = serde_json::from_str(r#"{"clock_ready":true}"#).unwrap();
    assert!(read.clock_ready);
    assert_eq!(read.late_max_us, 0);
    assert_eq!(read.tx_send_errors, 0);
}

/// #325: the pump's wake figures and the threads' scheduling, as
/// `GET /api/v1/program` serves them and the dashboard reads them back.
#[test]
fn the_pump_wake_and_thread_figures_round_trip_and_default_when_absent() {
    let f = DanteFigures {
        pump_rebootstraps: 3,
        pump_rebootstraps_late: 1,
        pump_rebootstraps_clock_back: 1,
        pump_rebootstraps_reanchor: 1,
        wake_behind_max_us: 7_400,
        wake_behind_minute_max_us: Some(900),
        wake_behind_buckets: vec![9_000, 40, 3, 1, 1, 0, 0, 0],
        late_wakes: 2,
        late_wakes_recent: vec![LateWake {
            unix_ms: 1_763_075_534_391,
            behind_us: 7_400,
            rebootstrap: true,
        }],
        threads: vec![MediaThread {
            thread: "pump".into(),
            scheduling: "mmcss_high".into(),
            mmcss_task: Some(2),
        }],
        ..dante()
    };
    let text = serde_json::to_string(&f).unwrap();
    assert!(text.contains(r#""mmcss_task":2"#), "{text}");
    assert!(text.contains(r#""rebootstrap":true"#), "{text}");
    assert_eq!(serde_json::from_str::<DanteFigures>(&text).unwrap(), f);
    let old: DanteFigures = serde_json::from_str(r#"{"clock_ready":true}"#).unwrap();
    assert_eq!(old.wake_behind_minute_max_us, None);
    assert!(old.threads.is_empty() && old.late_wakes_recent.is_empty());
    let line = r#"{"threads":[{"thread":"rx","scheduling":"highest","mmcss_task":null}]}"#;
    let none: DanteFigures = serde_json::from_str(line).unwrap();
    assert_eq!(none.threads[0].mmcss_task, None);
}

/// #324: the device's control ports and process id ride on
/// `outputs[i].dante` under these names; an older line without them reads 0.
#[test]
fn the_devices_ports_and_process_id_serialize_by_name() {
    let d = DanteFigures {
        arc: 4441,
        cmc: 8801,
        flows: 4456,
        process_id: 1,
        ..dante()
    };
    let json = serde_json::to_value(&d).unwrap();
    assert_eq!(
        (
            &json["arc"],
            &json["cmc"],
            &json["flows"],
            &json["process_id"]
        ),
        (
            &serde_json::json!(4441),
            &serde_json::json!(8801),
            &serde_json::json!(4456),
            &serde_json::json!(1)
        )
    );
    let back: DanteFigures = serde_json::from_value(json).unwrap();
    assert_eq!(back, d);
    let old: DanteFigures = serde_json::from_str(r#"{"clock_ready":true}"#).unwrap();
    assert_eq!((old.arc, old.cmc, old.flows, old.process_id), (0, 0, 0, 0));
}

/// #361: the operator reads the product as MediaPlayer, so neither Dante
/// conversion tip names the old SongPlayer.
#[test]
fn the_conversion_tips_name_the_product_mediaplayer() {
    for tip in [CONVERSION_TIP, NO_CONVERSION_TIP] {
        assert!(tip.contains("MediaPlayer len plynulo dorovnáva"), "{tip}");
        assert!(!tip.contains("SongPlayer"), "{tip}");
    }
}

/// #382: an output that waits for its network adapter says what is missing,
/// in words that fit an adapter.
#[test]
fn a_wait_for_the_adapter_names_what_is_missing() {
    let texts = [
        (
            "no_adapter",
            "sieťový adaptér s týmto názvom v počítači nie je",
        ),
        (
            "no_address",
            "sieťový adaptér Dante zatiaľ nemá adresu IP — výstup sa spustí sám, keď ju dostane",
        ),
        (
            "address_settling",
            "sieťový adaptér má inú adresu IP ako výstup — o pár sekúnd sa spustí na nej",
        ),
        (
            "many_addresses",
            "sieťový adaptér má viac adries IP — doplň tú, na ktorej má Dante bežať",
        ),
        (
            "address_changed",
            "sieťový adaptér Dante dostal inú adresu IP — výstup sa spúšťa na nej",
        ),
    ];
    for (code, text) in texts {
        assert_eq!(dante_reason_sk(code), text);
    }
}

/// #382: the address the device runs on rides on `outputs[i].dante`.
#[test]
fn the_devices_address_serializes_by_name() {
    let d = DanteFigures {
        ip: "10.77.7.21".into(),
        ..dante()
    };
    let json = serde_json::to_value(&d).unwrap();
    assert_eq!(json["ip"], "10.77.7.21");
    let old: DanteFigures = serde_json::from_str("{}").unwrap();
    assert_eq!(old.ip, "");
}
