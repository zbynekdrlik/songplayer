//! #403: an output entry's own gain (`gain_db`).

use super::*;

fn foh() -> OutputEntry {
    OutputEntry::vban(
        "out-1",
        "FOH",
        VbanDest {
            host: "fohabl.lan".to_string(),
            port: 6980,
            stream_name: "sp-program".to_string(),
            format: VbanSampleFormat::Int24,
        },
    )
}

#[test]
fn a_new_entry_is_at_0_db_and_writes_no_gain() {
    let e = foh();
    assert_eq!(e.gain_db, 0.0);
    let text = serde_json::to_string(&e).unwrap();
    assert!(!text.contains("gain_db"), "{text}");
    // A list stored before the field reads 0 dB.
    let back: OutputEntry = serde_json::from_str(&text).unwrap();
    assert_eq!(back.gain_db, 0.0);
    for entry in [
        new_vban(&[]),
        new_asio(&[], "ASIO4ALL v2"),
        new_dante(&[]),
        OutputEntry::asio(
            "out-2",
            "a",
            AsioDest {
                driver: "d".into(),
                channels: [0, 1],
                loop_check: false,
            },
        ),
        OutputEntry::dante(
            "out-3",
            "d",
            DanteDest {
                device: "SongPlayer".into(),
                ip: "10.0.0.2".into(),
                nic: None,
                latency_ms: None,
            },
        ),
    ] {
        assert_eq!(entry.gain_db, 0.0, "{}", entry.id);
    }
}

#[test]
fn a_gain_is_written_and_read_back() {
    let mut e = foh();
    e.gain_db = -20.5;
    let text = serde_json::to_string(&e).unwrap();
    assert!(text.contains(r#""gain_db":-20.5"#), "{text}");
    let back: OutputEntry = serde_json::from_str(&text).unwrap();
    assert_eq!(back, e);
}

#[test]
fn a_gain_within_the_range_is_valid_and_one_outside_is_refused() {
    for ok in [-60.0, -20.0, 0.0, 12.0] {
        let mut e = foh();
        e.gain_db = ok;
        assert_eq!(validate_entry(0, &e), Ok(()), "{ok}");
    }
    for bad in [-60.5, 12.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut e = foh();
        e.gain_db = bad;
        let err = validate_entry(2, &e).unwrap_err();
        assert_eq!(
            (err.field, err.problem),
            ("gain_db", Problem::GainOutOfRange)
        );
        assert_eq!(
            err.to_string(),
            "entry 3 (id out-1): gain_db must be a number from -60 to +12 dB"
        );
        assert_eq!(
            ListError::Entry(err).sk(),
            "Výstup 3 (out-1): pole „zisk“ musí byť číslo od −60 do +12 dB"
        );
    }
}

#[test]
fn the_gain_is_checked_after_the_delay() {
    let mut e = foh();
    e.delay_ms = crate::audio_delay::MAX_DELAY_MS + 1.0;
    e.gain_db = 99.0;
    assert_eq!(validate_entry(0, &e).unwrap_err().field, "delay_ms");
}

#[test]
fn a_list_with_a_gain_out_of_range_is_refused() {
    let mut e = foh();
    e.gain_db = 13.0;
    assert_eq!(
        validate_list(&[e]).unwrap_err().to_string(),
        "entry 1 (id out-1): gain_db must be a number from -60 to +12 dB"
    );
}
