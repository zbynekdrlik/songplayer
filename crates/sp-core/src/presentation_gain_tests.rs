use super::*;
use crate::audio_fx::{BandKind, EqBand};

fn fx(gain_db: f64) -> PlaylistFx {
    PlaylistFx {
        gain_db,
        eq: vec![EqBand {
            kind: BandKind::Peak,
            freq_hz: 1_000.0,
            gain_db: 3.0,
            q: 1.0,
            enabled: true,
        }],
    }
}

#[test]
fn the_stored_value_reads_as_a_gain_within_the_limits() {
    assert_eq!(gain_db(None), 0.0);
    assert_eq!(gain_db(Some("")), 0.0);
    assert_eq!(gain_db(Some("  ")), 0.0);
    assert_eq!(gain_db(Some("-6")), -6.0);
    assert_eq!(gain_db(Some(" -6.5 ")), -6.5);
    assert_eq!(gain_db(Some("3")), 3.0);
    assert_eq!(gain_db(Some("abc")), 0.0);
    assert_eq!(gain_db(Some("NaN")), 0.0);
    assert_eq!(gain_db(Some("inf")), 0.0);
    assert_eq!(gain_db(Some("-40")), GAIN_MIN_DB);
    assert_eq!(gain_db(Some("20")), GAIN_MAX_DB);
}

#[test]
fn the_patch_takes_blank_or_a_gain_within_the_limits() {
    assert_eq!(checked("other", " x "), Ok(" x ".to_string()));
    let key = SETTING_PRESENTATION_GAIN_DB;
    assert_eq!(checked(key, ""), Ok(String::new()));
    assert_eq!(checked(key, "  "), Ok(String::new()));
    assert_eq!(checked(key, " -6 "), Ok("-6".to_string()));
    assert_eq!(checked(key, "-30"), Ok("-30".to_string()));
    assert_eq!(checked(key, "12"), Ok("12".to_string()));
    for bad in ["x", "-30.1", "12.1", "NaN", "inf", "-6 dB"] {
        let e = checked(key, bad).unwrap_err();
        assert!(e.contains(SETTING_PRESENTATION_GAIN_DB), "{bad}: {e}");
    }
}

#[test]
fn zero_leaves_the_sound_as_it_is() {
    assert_eq!(with_global(fx(-2.0), 0.0), fx(-2.0));
}

#[test]
fn the_global_gain_adds_to_the_own_volume_and_never_to_the_eq() {
    assert_eq!(with_global(fx(-2.0), -6.0), fx(-8.0));
    assert_eq!(with_global(fx(0.0), 3.0), fx(3.0));
    // Clamped to the volume's limits, both ways.
    assert_eq!(with_global(fx(-28.0), -6.0), fx(GAIN_MIN_DB));
    assert_eq!(with_global(fx(10.0), 6.0), fx(GAIN_MAX_DB));
}

#[test]
fn the_field_shows_the_stored_gain() {
    assert_eq!(shown(None), "0");
    assert_eq!(shown(Some("")), "0");
    assert_eq!(shown(Some("-6")), "-6");
    assert_eq!(shown(Some(" -6.5 ")), "-6.5");
    assert_eq!(shown(Some("-40")), "-30");
}

#[test]
fn a_save_sends_the_gain_only_when_it_changed() {
    assert_eq!(to_send(None, "0"), None);
    assert_eq!(to_send(None, ""), None);
    assert_eq!(to_send(Some(""), " 0 "), None);
    assert_eq!(to_send(Some("-6"), "-6.0"), None);
    // #403 review: a blank field is never sent (a number input reports
    // unreadable text as "", and "" stored is 0 dB): 0 dB is typed as 0.
    assert_eq!(to_send(Some("-6"), ""), None);
    assert_eq!(
        to_send(Some("-6"), "0"),
        Some("0".to_string()),
        "back to 0 dB"
    );
    assert_eq!(to_send(None, " -6 "), Some("-6".to_string()));
    assert_eq!(to_send(Some("-6"), "-3"), Some("-3".to_string()));
    // Not a number: never sent; the field refuses it in Slovak.
    assert_eq!(to_send(Some("-6"), "abc"), None);
    assert_eq!(to_send(Some("-6"), "-"), None);
    // A word Rust's f64 parse reads as no finite number is no gain either.
    assert_eq!(to_send(Some("-6"), "inf"), None);
    assert_eq!(to_send(Some("-6"), "NaN"), None);
}

#[test]
fn a_blank_unreadable_or_out_of_range_gain_is_refused_in_slovak() {
    for ok in ["-6", " -30 ", "12", "0", "1e1"] {
        assert_eq!(refusal(ok), None, "{ok}");
    }
    for bad in ["", " ", "-", "abc", "12.5", "-30.5", "NaN", "inf"] {
        assert_eq!(
            refusal(bad),
            Some("Hlasitosť všetkých prezentácií musí byť číslo od −30 do +12 dB"),
            "{bad:?}"
        );
    }
}
