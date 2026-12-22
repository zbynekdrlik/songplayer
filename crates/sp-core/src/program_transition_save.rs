//! #405: what a Nastavenia save sends for the program transition. The form
//! saves itself whole on every change, and dcontroller sets the transition
//! too (`docs/rig-service.md`), so an open page sends the kind only when the
//! kind was changed there and the length only when the length was (#229's
//! rule): neither ever puts back what was set elsewhere.

use crate::config::{MAX_PROGRAM_TRANSITION_MS, program_transition_ms};

/// The `program_transition` a save sends: the chosen kind when it is not the
/// one the page loaded. An unset kind is the default `fade`; any other
/// stored text (the retired `obs`) is no choice, so a save writes it anew.
pub fn kind_to_send(loaded: Option<&str>, chosen: &str) -> Option<String> {
    let loaded = match loaded.map(str::trim) {
        None | Some("") => "fade",
        Some(stored) => stored,
    };
    (loaded != chosen).then(|| chosen.to_string())
}

/// The `program_transition_ms` a save sends: the typed length (trimmed) when
/// it is not the one the page showed for what it loaded.
pub fn ms_to_send(loaded: Option<&str>, typed: &str) -> Option<String> {
    let typed = typed.trim();
    let shown = program_transition_ms(loaded).min(MAX_PROGRAM_TRANSITION_MS);
    (typed != shown.to_string()).then(|| typed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_untouched_kind_or_length_is_never_sent() {
        for unset in [None, Some(""), Some(" fade ")] {
            assert_eq!(kind_to_send(unset, "fade"), None);
        }
        assert_eq!(kind_to_send(Some("cut"), "cut"), None);
        assert_eq!(ms_to_send(None, "300"), None);
        assert_eq!(ms_to_send(Some("700"), " 700 "), None);
        // Shown clamped, as the server plays it.
        assert_eq!(ms_to_send(Some("20000"), "10000"), None);
    }

    #[test]
    fn a_change_is_sent_and_so_is_a_retired_kind() {
        assert_eq!(kind_to_send(None, "cut").as_deref(), Some("cut"));
        assert_eq!(kind_to_send(Some("cut"), "fade").as_deref(), Some("fade"));
        assert_eq!(kind_to_send(Some("obs"), "fade").as_deref(), Some("fade"));
        assert_eq!(ms_to_send(Some("300"), " 500 ").as_deref(), Some("500"));
        assert_eq!(ms_to_send(Some("300"), "").as_deref(), Some(""));
    }
}
