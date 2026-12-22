//! #405: the machine's rig name.

use super::*;

#[test]
fn a_name_is_one_lower_case_host_label() {
    let longest = "a".repeat(63);
    for good in ["resolume-snv", "a", "7", "cam2", longest.as_str()] {
        assert!(valid_name(good), "{good}");
    }
    let too_long = "a".repeat(64);
    for bad in [
        "",
        "-a",
        "a-",
        "RESOLUME-SNV",
        "a.b",
        "a b",
        "počítač",
        "a_b",
        too_long.as_str(),
    ] {
        assert!(!valid_name(bad), "{bad}");
    }
}

#[test]
fn the_patch_takes_a_blank_or_a_name_trimmed_and_refuses_the_rest() {
    let check = |v: &str| checked(SETTING_RIG_MACHINE_NAME, v);
    assert_eq!(check("  "), Ok(String::new()));
    assert_eq!(check(" resolume-pp "), Ok("resolume-pp".to_string()));
    let refused = check("Bad Name!").unwrap_err();
    assert!(refused.starts_with("rig_machine_name must be 1 to 63 "));
    assert!(!refused.contains("Bad Name"), "never the value: {refused}");
    assert_eq!(checked("other", " X "), Ok(" X ".to_string()));
}

#[test]
fn a_blank_or_bad_stored_name_reads_as_the_computers_own_in_lower_case() {
    let name = |s, c| machine_name(s, c);
    assert_eq!(name(Some(" foh "), Some("PC")).as_deref(), Some("foh"));
    for unset in [None, Some(""), Some("  "), Some("Not A Name")] {
        assert_eq!(
            name(unset, Some("RESOLUME-SNV")).as_deref(),
            Some("resolume-snv")
        );
    }
    assert_eq!(name(None, None), None);
    assert_eq!(name(None, Some("  ")), None);
}

#[test]
fn the_form_refuses_what_the_server_would_and_sends_only_a_change() {
    assert_eq!(refusal(""), None);
    assert_eq!(refusal("resolume-snv"), None);
    assert_eq!(refusal("SNV"), Some(REFUSAL_SK));
    assert_eq!(to_send(None, " "), None);
    assert_eq!(to_send(Some("a"), " a "), None);
    assert_eq!(to_send(Some("a"), ""), Some(String::new()));
    assert_eq!(to_send(None, " b "), Some("b".to_string()));
}
