//! #364: the AirPlay settings.

use super::*;

#[test]
fn only_true_switches_it_on() {
    assert!(enabled(Some("true")));
    assert!(enabled(Some(" TRUE ")));
    assert!(!enabled(Some("false")));
    assert!(!enabled(Some("")));
    assert!(!enabled(Some("1")));
    assert!(!enabled(None));
}

#[test]
fn a_blank_name_is_the_default() {
    assert_eq!(name(None), "SongPlayer");
    assert_eq!(name(Some("  ")), "SongPlayer");
    assert_eq!(name(Some(" Sála SNV ")), "Sála SNV");
}

#[test]
fn only_four_digits_are_a_pin() {
    assert_eq!(pin(Some("0420")), Some("0420".to_string()));
    assert_eq!(pin(Some(" 1234 ")), Some("1234".to_string()));
    assert_eq!(pin(Some("123")), None);
    assert_eq!(pin(Some("12345")), None);
    assert_eq!(pin(Some("12a4")), None);
    assert_eq!(pin(Some("")), None);
    assert_eq!(pin(None), None);
}

#[test]
fn a_made_pin_is_four_digits_from_the_bytes() {
    assert_eq!(pin_from([0, 9, 10, 255]), "0905");
    assert!(pin(Some(&pin_from([7, 77, 177, 200]))).is_some());
}

#[test]
fn the_patch_check_stores_clean_values_and_refuses_bad_ones() {
    assert_eq!(
        checked(SETTING_AIRPLAY_ENABLED, " True "),
        Ok("true".into())
    );
    assert_eq!(checked(SETTING_AIRPLAY_ENABLED, ""), Ok("".into()));
    assert!(checked(SETTING_AIRPLAY_ENABLED, "yes").is_err());
    assert_eq!(checked(SETTING_AIRPLAY_NAME, " Sála "), Ok("Sála".into()));
    assert_eq!(checked(SETTING_AIRPLAY_NAME, ""), Ok("".into()));
    assert!(checked(SETTING_AIRPLAY_NAME, "a\"b").is_err());
    assert!(checked(SETTING_AIRPLAY_NAME, "a\\b").is_err());
    assert!(checked(SETTING_AIRPLAY_NAME, "a\nb").is_err());
    assert!(checked(SETTING_AIRPLAY_NAME, &"x".repeat(MAX_NAME_CHARS)).is_ok());
    assert!(checked(SETTING_AIRPLAY_NAME, &"x".repeat(MAX_NAME_CHARS + 1)).is_err());
    assert!(checked(SETTING_AIRPLAY_NAME, &"č".repeat(MAX_NAME_CHARS)).is_ok());
    assert_eq!(checked(SETTING_AIRPLAY_PIN, " 0042 "), Ok("0042".into()));
    assert!(checked(SETTING_AIRPLAY_PIN, "42").is_err());
    assert_eq!(checked("other_key", " x "), Ok(" x ".into()));
}
