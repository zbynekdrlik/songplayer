use super::*;
use crate::config::is_secret_setting;

/// A token-shaped value that is no secret (a literal would read as a leaked
/// one to the secret scan).
fn token() -> String {
    "k".repeat(24)
}

#[test]
fn a_name_is_one_lower_case_host_under_a_zone() {
    let label63 = "a".repeat(63);
    for good in [
        "spsnv.example.org",
        "sp-1.example.org",
        "a.b.c.example.org",
        "xn--kstl-5qa.example.org",
        "1.2.x3",
        format!("{label63}.example.org").as_str(),
    ] {
        assert!(valid_name(good), "{good}");
        assert_eq!(
            checked(SETTING_WEB_TLS_NAME, good),
            Ok(good.to_string()),
            "{good}"
        );
    }
    let label64 = "a".repeat(64);
    for bad in [
        "example.org",
        "localhost",
        "SPSNV.example.org",
        "https://spsnv.example.org",
        "spsnv.example.org:443",
        "spsnv.example.org/zdielat",
        "*.example.org",
        "spsnv.example.org.",
        ".spsnv.example.org",
        "spsnv..example.org",
        "-a.example.org",
        "a-.example.org",
        "a b.example.org",
        "a_b.example.org",
        "ž.example.org",
        "..\\..\\x.y",
        "10.77.9.201",
        "a.example.org,b.example.org",
        format!("{label64}.example.org").as_str(),
    ] {
        assert!(!valid_name(bad), "{bad}");
        let refusal = checked(SETTING_WEB_TLS_NAME, bad).unwrap_err();
        assert!(
            refusal.starts_with("web_tls_name must be one lower-case host name under a zone"),
            "{refusal}"
        );
        assert_eq!(name_refusal(bad), Some(NAME_REFUSAL_SK), "{bad}");
    }
}

#[test]
fn the_whole_name_is_at_most_253_characters() {
    let label = "a".repeat(62);
    // 3 × 63 + 1 + rest: 253 and 254 characters in valid labels.
    let name = |last: usize| format!("{label}.{label}.{label}.{}.org", "b".repeat(last));
    assert_eq!(name(60).len(), 253);
    assert!(valid_name(&name(60)));
    assert_eq!(name(61).len(), 254);
    assert!(!valid_name(&name(61)));
}

#[test]
fn a_blank_value_switches_off_and_outer_spaces_are_cut() {
    assert_eq!(checked(SETTING_WEB_TLS_NAME, "  "), Ok(String::new()));
    assert_eq!(
        checked(SETTING_WEB_TLS_NAME, " spsnv.example.org\n"),
        Ok("spsnv.example.org".to_string())
    );
    assert_eq!(checked(SETTING_ACME_CF_TOKEN, ""), Ok(String::new()));
    assert_eq!(
        checked(SETTING_ACME_CF_TOKEN, &format!(" {}\n", token())),
        Ok(token())
    );
    assert_eq!(name_refusal(""), None);
    assert_eq!(token_refusal(""), None);
}

#[test]
fn a_token_is_20_to_256_letters_digits_underscores_or_dashes() {
    assert!(valid_token(&"a".repeat(20)));
    assert!(valid_token(&"Z".repeat(256)));
    assert!(valid_token("aA0_-aA0_-aA0_-aA0_-"));
    for bad in [
        "a".repeat(19),
        "a".repeat(257),
        format!("{} x", token()),
        format!("{}\"", token()),
        format!("{}ž", token()),
    ] {
        assert!(!valid_token(&bad));
        let refusal = checked(SETTING_ACME_CF_TOKEN, &bad).unwrap_err();
        assert_eq!(
            refusal, "acme_cf_token must be 20 to 256 letters, digits, _ or -",
            "never the value"
        );
        assert_eq!(token_refusal(&bad), Some(TOKEN_REFUSAL_SK));
    }
    // The mask of an untouched field is no token, but keeps the stored one.
    assert_eq!(token_refusal(SECRET_MASK), None);
    assert!(!valid_token(SECRET_MASK));
}

#[test]
fn every_other_setting_passes_unchanged() {
    assert_eq!(
        checked("node_name", " Snv:1/x "),
        Ok(" Snv:1/x ".to_string())
    );
}

#[test]
fn the_token_is_a_secret_setting_and_the_name_is_not() {
    assert!(crate::config::SECRET_SETTINGS.contains(&SETTING_ACME_CF_TOKEN));
    assert!(is_secret_setting(SETTING_ACME_CF_TOKEN));
    assert!(!is_secret_setting(SETTING_WEB_TLS_NAME));
}

#[test]
fn only_a_valid_stored_value_counts() {
    assert_eq!(configured_name(None), None);
    assert_eq!(configured_name(Some("")), None);
    assert_eq!(configured_name(Some("..\\..\\evil.x.y")), None);
    assert_eq!(
        configured_name(Some(" spsnv.example.org ")),
        Some("spsnv.example.org".to_string())
    );
    assert_eq!(configured_token(None), None);
    assert_eq!(configured_token(Some("  ")), None);
    assert_eq!(configured_token(Some("short")), None);
    assert_eq!(
        configured_token(Some(&format!("{} ", token()))),
        Some(token())
    );
}

#[test]
fn a_save_sends_only_a_changed_field() {
    assert_eq!(to_send(None, ""), None);
    assert_eq!(to_send(Some(SECRET_MASK), SECRET_MASK), None);
    assert_eq!(
        to_send(Some("a.example.org"), " a.example.org "),
        None,
        "outer spaces are no change"
    );
    assert_eq!(
        to_send(None, "a.example.org"),
        Some("a.example.org".to_string())
    );
    assert_eq!(
        to_send(Some("a.example.org"), ""),
        Some(String::new()),
        "a cleared name is sent"
    );
}

#[test]
fn the_status_goes_over_the_wire_by_name() {
    let status = WebTlsStatus {
        name: Some("spsnv.example.org".into()),
        state: WebTlsState::ServingRenewalFailed,
        listening: true,
        not_after: Some(1_800_000_000),
        last_error: Some("HTTP 500".into()),
        next_attempt: Some(1_790_000_000),
    };
    let json = serde_json::to_value(&status).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "name": "spsnv.example.org",
            "state": "serving_renewal_failed",
            "listening": true,
            "not_after": 1_800_000_000,
            "last_error": "HTTP 500",
            "next_attempt": 1_790_000_000,
        })
    );
    assert_eq!(
        serde_json::from_value::<WebTlsStatus>(json).unwrap(),
        status
    );
    for (state, word) in [
        (WebTlsState::Off, "off"),
        (WebTlsState::NoToken, "no_token"),
        (WebTlsState::Waiting, "waiting"),
        (WebTlsState::Serving, "serving"),
    ] {
        assert_eq!(serde_json::to_value(state).unwrap(), word);
    }
    // A status without the block (an older server) reads as off.
    let none: WebTlsStatus = serde_json::from_str("{}").unwrap();
    assert_eq!(none, WebTlsStatus::default());
    assert_eq!(none.state, WebTlsState::Off);
}

#[test]
fn the_https_address_of_a_page() {
    assert_eq!(
        https_url("spsnv.example.org", "/zdielat"),
        "https://spsnv.example.org/zdielat"
    );
}

fn at(day: u32, month: u32, hour: u32, minute: u32) -> Option<LocalTime> {
    Some(LocalTime {
        day,
        month,
        hour,
        minute,
        second: 0,
    })
}

#[test]
fn the_state_line_reads_in_slovak() {
    let now = 1_000;
    let line = |status: WebTlsStatus| {
        let end = status.not_after.and(at(19, 3, 1, 0));
        let next = status.next_attempt.and(at(19, 12, 14, 5));
        line_sk(&status, now, end, next)
    };
    let base = WebTlsStatus {
        name: Some("spsnv.example.org".into()),
        ..WebTlsStatus::default()
    };
    assert_eq!(
        line(WebTlsStatus::default()),
        "HTTPS: vypnuté — názov nie je nastavený"
    );
    assert_eq!(
        line(WebTlsStatus {
            state: WebTlsState::NoToken,
            listening: true,
            last_error: Some("no token".into()),
            next_attempt: Some(now + 300),
            ..base.clone()
        }),
        "HTTPS: https://spsnv.example.org čaká — chýba token Cloudflare pre certifikát"
    );
    let waiting = WebTlsStatus {
        state: WebTlsState::Waiting,
        ..base.clone()
    };
    assert_eq!(
        line(waiting.clone()),
        "HTTPS: https://spsnv.example.org čaká — získava sa certifikát…"
    );
    assert_eq!(
        line(WebTlsStatus {
            last_error: Some("in use".into()),
            ..waiting.clone()
        }),
        "HTTPS: https://spsnv.example.org nebeží — port 443 sa nedá otvoriť, skúša sa každú minútu"
    );
    assert_eq!(
        line(WebTlsStatus {
            listening: true,
            last_error: Some("HTTP 500".into()),
            next_attempt: Some(now + 60),
            ..waiting
        }),
        "HTTPS: https://spsnv.example.org čaká — certifikát sa nepodarilo získať, ďalší pokus 19.12. 14:05"
    );
    let serving = WebTlsStatus {
        state: WebTlsState::Serving,
        listening: true,
        not_after: Some(now + 1),
        ..base
    };
    assert_eq!(
        line(serving.clone()),
        "HTTPS: https://spsnv.example.org beží, certifikát platí do 19.3."
    );
    assert_eq!(
        line(WebTlsStatus {
            last_error: Some("disk full".into()),
            ..serving.clone()
        }),
        "HTTPS: https://spsnv.example.org beží, certifikát platí do 19.3., ale nepodarilo sa ho uložiť na disk"
    );
    let failed = WebTlsStatus {
        state: WebTlsState::ServingRenewalFailed,
        last_error: Some("HTTP 500".into()),
        next_attempt: Some(now + 60),
        ..serving
    };
    assert_eq!(
        line(failed.clone()),
        "HTTPS: https://spsnv.example.org beží, certifikát platí do 19.3., ale obnova zlyhala, ďalší pokus 19.12. 14:05"
    );
    assert_eq!(
        line(WebTlsStatus {
            not_after: Some(now),
            ..failed
        }),
        "HTTPS: https://spsnv.example.org beží, certifikát vypršal 19.3., ale obnova zlyhala, ďalší pokus 19.12. 14:05"
    );
}
