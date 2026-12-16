//! #403: the output gain's range, maths, stored read, PATCH check and send.

use super::*;

#[test]
fn the_range_is_minus_60_to_plus_12_db_inclusive() {
    assert!(in_range(-60.0));
    assert!(in_range(12.0));
    assert!(in_range(0.0));
    assert!(!in_range(-60.000_001));
    assert!(!in_range(12.000_001));
    assert!(!in_range(f64::NAN));
    assert!(!in_range(f64::INFINITY));
}

#[test]
fn db_maps_to_the_exact_linear_factor() {
    assert_eq!(db_to_linear(0.0), 1.0);
    assert_eq!(db_to_linear(20.0), 10.0);
    assert_eq!(db_to_linear(-20.0), 0.1);
    assert!((db_to_linear(-60.0) - 0.001).abs() < 1e-15);
    assert!((db_to_linear(6.0) - 1.995_262_314_968_879_6).abs() < 1e-15);
    assert!((db_to_linear(-6.0) - 0.501_187_233_627_272_2).abs() < 1e-15);
}

#[test]
fn a_typed_gain_reads_a_point_or_a_slovak_comma() {
    assert_eq!(parse_typed(" -6.5 "), Some(-6.5));
    assert_eq!(parse_typed("-6,5"), Some(-6.5));
    assert_eq!(parse_typed("3"), Some(3.0));
    assert_eq!(parse_typed(""), None);
    assert_eq!(parse_typed("x"), None);
    assert_eq!(parse_typed("NaN"), None);
    assert_eq!(parse_typed("inf"), None);
}

#[test]
fn the_stored_value_reads_as_a_gain_within_the_range() {
    assert_eq!(gain_db(None), 0.0);
    assert_eq!(gain_db(Some("")), 0.0);
    assert_eq!(gain_db(Some(" -20 ")), -20.0);
    assert_eq!(gain_db(Some("3.5")), 3.5);
    assert_eq!(gain_db(Some("abc")), 0.0);
    assert_eq!(gain_db(Some("NaN")), 0.0);
    assert_eq!(gain_db(Some("-80")), GAIN_MIN_DB);
    assert_eq!(gain_db(Some("20")), GAIN_MAX_DB);
}

#[test]
fn the_patch_takes_blank_or_a_gain_within_the_range() {
    assert_eq!(checked("other", " x "), Ok(" x ".to_string()));
    let key = SETTING_PROGRAM_NDI_GAIN_DB;
    assert_eq!(checked(key, ""), Ok(String::new()));
    assert_eq!(checked(key, "  "), Ok(String::new()));
    assert_eq!(checked(key, " -20 "), Ok("-20".to_string()));
    assert_eq!(checked(key, "-60"), Ok("-60".to_string()));
    assert_eq!(checked(key, "12"), Ok("12".to_string()));
    for bad in ["x", "-60.1", "12.1", "NaN", "inf", "-6 dB"] {
        let e = checked(key, bad).unwrap_err();
        assert_eq!(
            e, "program_ndi_gain_db must be a number of dB from -60 to 12",
            "{bad}"
        );
    }
}

#[test]
fn the_field_shows_the_stored_gain() {
    assert_eq!(shown(None), "0");
    assert_eq!(shown(Some("-20")), "-20");
    assert_eq!(shown(Some("2.5")), "2.5");
}

#[test]
fn a_save_sends_the_gain_only_when_it_changed() {
    assert_eq!(to_send(None, "0"), None);
    assert_eq!(to_send(None, ""), None);
    assert_eq!(to_send(Some("-20"), "-20"), None);
    assert_eq!(to_send(Some("-20"), "-20,0"), None);
    assert_eq!(to_send(Some("-20"), "-18"), Some("-18".to_string()));
    assert_eq!(to_send(Some("-20"), "-6,5"), Some("-6.5".to_string()));
    assert_eq!(to_send(None, "3"), Some("3".to_string()));
    // #403 review: a blank or unreadable field is never sent. A number input
    // reports "-", "1e" or "−20" as "", and "" would store 0 dB: PP's NDI at
    // −20 dB would jump +20 dB. The field refuses it in Slovak instead.
    assert_eq!(to_send(Some("-20"), " "), None);
    assert_eq!(to_send(Some("-20"), ""), None);
    assert_eq!(to_send(Some("-20"), "abc"), None);
    assert_eq!(to_send(None, "-"), None);
}

#[test]
fn a_blank_unreadable_or_out_of_range_ndi_gain_is_refused_in_slovak() {
    for ok in ["-20", " -60 ", "12", "0", "-6,5"] {
        assert_eq!(refusal(ok), None, "{ok}");
    }
    for bad in ["", " ", "-", "abc", "12.5", "-60.5", "NaN"] {
        assert_eq!(
            refusal(bad),
            Some("Zisk zvuku NDI SP-program musí byť číslo od −60 do +12 dB"),
            "{bad:?}"
        );
    }
}
