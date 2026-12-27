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
    assert_eq!(name(None, None), "SongPlayer");
    assert_eq!(name(Some("  "), Some(" ")), "SongPlayer");
    assert_eq!(name(Some(" Sála SNV "), Some("pp")), "Sála SNV");
}

/// Two halls, two receivers a phone can tell apart.
#[test]
fn a_node_with_a_name_is_listed_by_it() {
    assert_eq!(name(None, Some("snv")), "SongPlayer SNV");
    assert_eq!(name(Some(""), Some(" pp ")), "SongPlayer PP");
    // A node name that makes no valid receiver name is left out.
    assert_eq!(name(None, Some("a\"b")), "SongPlayer");
    assert_eq!(name(None, Some(&"x".repeat(MAX_NAME_CHARS))), "SongPlayer");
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

#[test]
fn the_page_line_tells_how_to_cast_and_why_it_waits() {
    assert_eq!(status_line_sk(None), "AirPlay: stav sa načítava…");
    let off = AirplayStatus::default();
    assert!(status_line_sk(Some(&off)).starts_with("AirPlay je vypnutý"));
    let on = AirplayStatus {
        enabled: true,
        state: "running".into(),
        name: "Sála".into(),
        pin: Some("0719".into()),
        ..AirplayStatus::default()
    };
    assert_eq!(
        status_line_sk(Some(&on)),
        "Na iPhone / iPade: Ovládacie centrum → Zrkadlenie obrazovky → „Sála“, PIN 0719. \
         Telefón musí byť na Wi-Fi sály."
    );
    let no_pin = AirplayStatus {
        pin: None,
        ..on.clone()
    };
    assert_eq!(status_line_sk(Some(&no_pin)), "AirPlay beží ako „Sála“.");
    let waiting = AirplayStatus {
        state: "waiting".into(),
        reason: Some("UxPlay exited: code 1".into()),
        ..on.clone()
    };
    assert_eq!(
        status_line_sk(Some(&waiting)),
        "AirPlay čaká na nové spustenie (dôvod v bublinovej nápovede)."
    );
    let starting = AirplayStatus {
        state: "waiting".into(),
        ..on
    };
    assert_eq!(status_line_sk(Some(&starting)), "AirPlay sa spúšťa…");
}

#[test]
fn a_name_that_starts_like_an_option_is_refused() {
    // UxPlay reads an argument that starts with `-` as its next option
    assert!(checked(SETTING_AIRPLAY_NAME, "-Sála").is_err());
    assert!(checked(SETTING_AIRPLAY_NAME, " -Sála").is_err());
    assert!(checked(SETTING_AIRPLAY_NAME, "Sála-SNV").is_ok());
}

#[test]
fn a_save_sends_only_the_fields_that_changed() {
    let read = PanelValues {
        enabled: false,
        name: "Sála".into(),
        pin: "1234".into(),
    };
    assert_eq!(read.changes(&read), []);
    let on = PanelValues {
        enabled: true,
        ..read.clone()
    };
    assert_eq!(
        on.changes(&read),
        [(SETTING_AIRPLAY_ENABLED.to_string(), "true".to_string())]
    );
    let renamed = PanelValues {
        name: "Hala".into(),
        ..read.clone()
    };
    assert_eq!(
        renamed.changes(&read),
        [(SETTING_AIRPLAY_NAME.to_string(), "Hala".to_string())]
    );
    let blanked = PanelValues {
        pin: String::new(),
        ..read.clone()
    };
    assert_eq!(
        blanked.changes(&read),
        [(SETTING_AIRPLAY_PIN.to_string(), String::new())]
    );
}
