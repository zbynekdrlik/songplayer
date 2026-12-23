use super::*;
use crate::audio_outputs::{
    AsioDest, DanteDest, OutputEntry, VbanDest, VbanSampleFormat, new_asio, new_dante, new_vban,
    validate_entry, validate_list,
};

fn dante(latency_ms: Option<u32>) -> OutputEntry {
    OutputEntry::dante(
        "out-4",
        "Dante",
        DanteDest {
            device: "songplayer-pp".into(),
            ip: "10.0.0.2".into(),
            nic: None,
            latency_ms,
        },
    )
}

#[test]
fn a_whole_delay_is_written_as_an_integer_and_a_fraction_as_it_is() {
    // A version before #289 step 4 reads whole milliseconds only.
    let mut e = dante(None);
    e.delay_ms = 85.0;
    let text = serde_json::to_string(&e).unwrap();
    assert!(text.contains(r#""delay_ms":85,"#), "{text}");
    e.delay_ms = 84.312;
    let text = serde_json::to_string(&e).unwrap();
    assert!(text.contains(r#""delay_ms":84.312,"#), "{text}");
    let back: OutputEntry = serde_json::from_str(&text).unwrap();
    assert_eq!(back, e);
    let whole: OutputEntry = serde_json::from_str(&text.replace("84.312", "84")).unwrap();
    assert_eq!(whole.delay_ms, 84.0);
}

#[test]
fn an_absent_delay_is_the_default_and_an_absent_flag_is_off() {
    let e: OutputEntry =
        serde_json::from_str(r#"{"id":"out-1","name":"a","type":"vban"}"#).unwrap();
    assert_eq!(e.delay_ms, DEFAULT_DELAY_MS);
    assert!(!e.hand_off_delay);
}

#[test]
fn the_flag_and_the_dante_latency_are_written_only_when_set() {
    let text = serde_json::to_string(&dante(None)).unwrap();
    assert!(!text.contains("hand_off_delay") && !text.contains("latency_ms"));
    let mut e = dante(Some(25));
    e.hand_off_delay = true;
    let text = serde_json::to_string(&e).unwrap();
    assert!(text.contains(r#""hand_off_delay":true"#), "{text}");
    assert!(text.contains(r#""latency_ms":25"#), "{text}");
    assert_eq!(serde_json::from_str::<OutputEntry>(&text).unwrap(), e);
}

#[test]
fn a_delay_is_a_number_from_0_to_2500() {
    let with = |ms: f64| {
        let mut e = dante(None);
        e.delay_ms = ms;
        validate_entry(0, &e).map_err(|e| e.to_string())
    };
    for ok in [0.0, 0.5, 84.312, MAX_DELAY_MS] {
        assert_eq!(with(ok), Ok(()), "{ok}");
    }
    for bad in [-0.1, 2_500.001, f64::NAN, f64::INFINITY] {
        assert_eq!(
            with(bad).unwrap_err(),
            "entry 1 (id out-4): delay_ms must be a number from 0 to 2500 ms",
            "{bad}"
        );
    }
    // Every delay stored before (0 to 2000) still fits with its seed.
    assert!(in_range(2_000.0 + 83.4));
}

#[test]
fn a_dante_latency_is_6_to_100_ms() {
    let with = |ms| validate_entry(0, &dante(Some(ms))).map_err(|e| e.to_string());
    for ok in [6, 25, 100] {
        assert_eq!(with(ok), Ok(()), "{ok}");
    }
    for bad in [0, 5, 101] {
        assert_eq!(
            with(bad).unwrap_err(),
            "entry 1 (id out-4): dante.latency_ms must be a whole number from 6 to 100 ms",
            "{bad}"
        );
    }
    assert_eq!(
        validate_list(&[dante(Some(5))]).unwrap_err().sk(),
        "Výstup 1 (out-4): pole „latencia Dante“ musí byť celé číslo od 6 do 100 ms"
    );
}

#[test]
fn a_new_output_starts_at_the_default_delay_with_no_flag() {
    for e in [new_vban(&[]), new_asio(&[], "DVS"), new_dante(&[])] {
        assert_eq!(e.delay_ms, 85.0, "{}", e.id);
        assert!(!e.hand_off_delay);
    }
    assert_eq!(new_dante(&[]).dante.unwrap().latency_ms, None);
}

#[test]
fn a_typed_delay_takes_a_comma_and_clears_the_flag() {
    assert_eq!(parse_typed(" 84,3 "), Some(84.3));
    assert_eq!(parse_typed("84.3"), Some(84.3));
    assert_eq!(parse_typed("15"), Some(15.0));
    for bad in ["", "x", "1 0", "inf", "NaN"] {
        assert_eq!(parse_typed(bad), None, "{bad:?}");
    }
    let mut e = dante(None);
    e.hand_off_delay = true;
    set_typed(&mut e, 90.0);
    assert_eq!((e.delay_ms, e.hand_off_delay), (90.0, false));
}

#[test]
fn a_delay_is_shown_without_float_noise() {
    assert_eq!(shown(0.0), "0");
    assert_eq!(shown(85.0), "85");
    assert_eq!(shown(84.312_499_9), "84.312");
    assert_eq!(shown(66.6666), "66.667");
    assert_eq!(shown_sk(84.312), "84,3");
    assert_eq!(shown_sk(85.0), "85");
}

#[test]
fn a_delay_under_the_least_one_is_named() {
    assert_eq!(
        plays_later_sk(20.0, Some(33.4), false),
        Some(
            "nastavené oneskorenie 20 ms je kratšie, než tento výstup dokáže — hrá s 33,4 ms"
                .into()
        )
    );
    assert_eq!(plays_later_sk(33.4, Some(33.4), false), None);
    // What rounding to a thousandth leaves is no shorter delay.
    assert_eq!(plays_later_sk(17.708, Some(17.7084), false), None);
    assert_eq!(plays_later_sk(0.0, Some(0.01), false), None, "the bound");
    assert!(plays_later_sk(17.69, Some(17.7084), false).is_some());
    assert_eq!(plays_later_sk(20.0, None, false), None, "not known yet");
    assert_eq!(plays_later_sk(0.0, Some(33.4), true), None, "the old basis");
}

#[test]
fn the_server_names_it_in_english() {
    assert_eq!(
        plays_later(20.0, Some(33.44), false).unwrap(),
        "delay_ms 20 is less than this output can play: it plays at 33.44 ms"
    );
    assert_eq!(plays_later(40.0, Some(33.44), false), None);
}

#[test]
fn vban_and_asio_take_the_same_fields() {
    let vban = OutputEntry::vban(
        "out-1",
        "a",
        VbanDest {
            host: "h".into(),
            port: 1,
            stream_name: "s".into(),
            format: VbanSampleFormat::Int24,
        },
    );
    let asio = OutputEntry::asio(
        "out-2",
        "b",
        AsioDest {
            driver: "d".into(),
            channels: [0, 1],
            loop_check: false,
        },
    );
    for e in [vban, asio] {
        assert_eq!((e.delay_ms, e.hand_off_delay), (0.0, false));
    }
}

/// #289 review M5: a longer Dante latency moves the sound once the delay is
/// under the least one it allows, and always while the number still counts
/// the old way: the hint says the first, and names the second.
#[test]
fn the_dante_latency_hint_says_when_the_sound_moves() {
    let hint = dante_latency_hint_sk(false);
    assert!(hint.contains("zvuk posunie len vtedy, keď oneskorenie prestane stačiť"));
    assert!(!hint.contains("neposunie"));
    let old = dante_latency_hint_sk(true);
    assert!(old.contains("sa dá zmeniť, až keď"), "{old}");
}

#[test]
fn a_settings_patch_keeps_every_value_but_the_older_versions_keys() {
    assert_eq!(checked("ndi_gain_db", "-6").as_deref(), Ok("-6"));
    assert_eq!(checked(SETTING_AUDIO_OUTPUTS, "[]").as_deref(), Ok("[]"));
    for key in [LEGACY_AUDIO_OUTPUTS_KEY, LEGACY_LOW_LATENCY_KEY] {
        let refused = checked(key, "[]").unwrap_err();
        assert!(refused.starts_with(key), "{refused}");
        assert!(refused.contains(SETTING_AUDIO_OUTPUTS), "{refused}");
    }
}
