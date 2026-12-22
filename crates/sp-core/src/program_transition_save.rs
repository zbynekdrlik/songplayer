//! #405: what a Nastavenia save sends for the program transition. The form
//! saves itself whole on every change, and dcontroller sets the transition
//! too (`docs/rig-service.md`), so an open page sends the pair only when it
//! was changed there (#229's rule) and never puts the old one back.

use crate::config::{MAX_PROGRAM_TRANSITION_MS, program_transition_ms};

/// Whether a save sends `program_transition` and `program_transition_ms`
/// (both or neither): the chosen kind or the typed length differs from what
/// the page loaded. An unset kind is the default `fade`; any other stored
/// text that is not the chosen kind (the retired `obs`) is a change, so a
/// save writes it anew. The length is compared as the form shows it.
pub fn sends_transition(
    loaded_kind: Option<&str>,
    loaded_ms: Option<&str>,
    kind: &str,
    typed_ms: &str,
) -> bool {
    let loaded_kind = match loaded_kind.map(str::trim) {
        None | Some("") => "fade",
        Some(stored) => stored,
    };
    let loaded_ms = program_transition_ms(loaded_ms).min(MAX_PROGRAM_TRANSITION_MS);
    loaded_kind != kind || typed_ms.trim() != loaded_ms.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_untouched_transition_is_never_sent() {
        assert!(!sends_transition(None, None, "fade", "300"));
        assert!(!sends_transition(Some(""), Some(""), "fade", "300"));
        assert!(!sends_transition(
            Some(" cut "),
            Some("700"),
            "cut",
            " 700 "
        ));
        // Shown clamped, as the server plays it.
        assert!(!sends_transition(
            Some("fade"),
            Some("20000"),
            "fade",
            "10000"
        ));
    }

    #[test]
    fn a_changed_kind_or_length_is_sent_and_so_is_a_retired_kind() {
        assert!(sends_transition(Some("fade"), Some("300"), "cut", "300"));
        assert!(sends_transition(Some("fade"), Some("300"), "fade", "500"));
        assert!(sends_transition(Some("fade"), Some("300"), "fade", ""));
        assert!(sends_transition(None, None, "cut", "300"));
        assert!(sends_transition(Some("obs"), Some("300"), "fade", "300"));
    }
}
