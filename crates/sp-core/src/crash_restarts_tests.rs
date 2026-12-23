use super::*;

const NOW: i64 = 1_800_000_000_000;

fn end(ago_ms: i64, streak: u32, restart_in_s: Option<u32>) -> CrashEnd {
    CrashEnd {
        at_ms: NOW - ago_ms,
        exit_code: Some(0xC000_0005),
        ran_s: 40,
        streak,
        restart_in_s,
    }
}

fn status(kept: Option<bool>, ends: Vec<CrashEnd>) -> CrashRestarts {
    CrashRestarts {
        kept,
        ends,
        now_ms: NOW,
        error: None,
    }
}

#[test]
fn an_exit_code_is_written_small_or_as_a_windows_status() {
    assert_eq!(code_text(1), "1");
    assert_eq!(code_text(0xFFFF), "65535");
    assert_eq!(code_text(0x1_0000), "0x00010000");
    assert_eq!(code_text(0xC000_0005), "0xC0000005");
}

#[test]
fn nothing_is_shown_while_all_is_well_or_nobody_can_say() {
    assert_eq!(label(&status(Some(true), vec![])), None);
    assert_eq!(label(&status(None, vec![])), None);
}

#[test]
fn an_app_nobody_watches_says_so() {
    let (tone, text, tip) = label(&status(Some(false), vec![])).unwrap();
    assert_eq!(tone, HealthTone::Warn);
    assert_eq!(text, "Po páde sa nespustí");
    assert!(tip.contains("sama sa nespustí"), "{tip}");
}

/// Its last crash may be missing: never "all is well".
#[test]
fn a_record_that_is_not_complete_says_so() {
    let broken = |kept, ends| {
        let error = Some("crash-restarts.json: refused".to_string());
        label(&CrashRestarts {
            error,
            ..status(kept, ends)
        })
        .unwrap()
    };
    let missing = "Záznam o pádoch nie je úplný, niektorý pád v ňom môže chýbať \
                   (crash-restarts.json: refused).";
    let alone = (
        HealthTone::Warn,
        "Záznam o pádoch nie je úplný".to_string(),
        missing.to_string(),
    );
    assert_eq!(broken(Some(true), vec![]), alone);
    // What is known goes first, with its own tone.
    let (tone, text, tip) = broken(Some(false), vec![]);
    assert_eq!(
        (tone, text.as_str()),
        (HealthTone::Warn, "Po páde sa nespustí")
    );
    assert!(tip.ends_with(&format!(" {missing}")), "{tip}");
    let (tone, text, tip) = broken(Some(true), vec![end(900_000, 6, None)]);
    assert_eq!(
        (tone, text.as_str()),
        (HealthTone::Error, "Aplikácia spadla pred 15 min")
    );
    assert!(tip.ends_with(&format!(" {missing}")), "{tip}");
}

#[test]
fn one_crash_with_a_restart_is_amber() {
    let (tone, text, tip) = label(&status(Some(true), vec![end(300_000, 1, Some(2))])).unwrap();
    assert_eq!(tone, HealthTone::Warn);
    assert_eq!(text, "Aplikácia spadla pred 5 min");
    assert_eq!(
        tip,
        "Naposledy spadla pred 5 min (kód 0xC0000005). Spustila sa znova sama."
    );
}

#[test]
fn the_newest_of_several_crashes_is_the_one_told() {
    let mut newest = end(120_000, 2, Some(5));
    newest.exit_code = None;
    let (tone, text, tip) = label(&status(None, vec![end(300_000, 1, Some(2)), newest])).unwrap();
    assert_eq!(tone, HealthTone::Warn);
    assert_eq!(text, "Aplikácia spadla 2× za 24 h");
    assert!(
        tip.starts_with("Naposledy spadla pred 2 min (neznámy kód)."),
        "{tip}"
    );
}

#[test]
fn the_last_try_warns_until_the_app_has_settled() {
    let last_try = |ago_ms| label(&status(Some(true), vec![end(ago_ms, 5, Some(300))])).unwrap();
    // It came back 300 s after the crash and settles 600 s later.
    let (tone, _, tip) = last_try(899_999);
    assert_eq!(tone, HealthTone::Error);
    assert!(tip.contains("už sa nespustí"), "{tip}");
    assert_eq!(last_try(900_000).0, HealthTone::Warn);
    let fourth = label(&status(Some(true), vec![end(1_000, 4, Some(60))])).unwrap();
    assert_eq!(fourth.0, HealthTone::Warn);
}

#[test]
fn a_crash_loop_that_ended_and_a_lost_keeper_are_red() {
    let (tone, _, tip) = label(&status(Some(true), vec![end(900_000, 6, None)])).unwrap();
    assert_eq!(tone, HealthTone::Error);
    assert!(tip.contains("Padala stále dookola"), "{tip}");
    let (tone, _, tip) = label(&status(Some(false), vec![end(1_000, 1, Some(2))])).unwrap();
    assert_eq!(tone, HealthTone::Error);
    assert!(tip.contains("sama sa nespustí"), "{tip}");
}
