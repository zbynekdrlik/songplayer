//! #405: this PC's name on the rig (dcontroller's Map groups the services of
//! one machine by it, `docs/rig-service.md`): the setting
//! `rig_machine_name`, its check, and Nastavenia's texts. The contract's
//! routes are sp-server's (`rig/`).

/// The setting: the machine's rig name. Blank = the computer's own name in
/// lower case ([`machine_name`]).
pub const SETTING_RIG_MACHINE_NAME: &str = "rig_machine_name";

/// The longest name: one label of a host name.
pub const MAX_MACHINE_NAME_LEN: usize = 63;

/// Whether `name` is one host-like label: lower-case letters, digits and
/// hyphens, no hyphen at either end.
pub fn valid_name(name: &str) -> bool {
    (1..=MAX_MACHINE_NAME_LEN).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The settings PATCH check: `rig_machine_name` takes `""` or a
/// [`valid_name`], stored trimmed; every other key passes unchanged.
pub fn checked(key: &str, value: &str) -> Result<String, String> {
    if key != SETTING_RIG_MACHINE_NAME {
        return Ok(value.to_string());
    }
    let v = value.trim();
    if v.is_empty() || valid_name(v) {
        return Ok(v.to_string());
    }
    Err(format!(
        "{SETTING_RIG_MACHINE_NAME} must be 1 to {MAX_MACHINE_NAME_LEN} lower-case letters, digits or hyphens, no hyphen at either end"
    ))
}

/// The machine's name on the rig: the stored one, else the computer's own
/// name in lower case; `None` when neither names it (a stored value that is
/// no name, written past the checked PATCH, counts as unset).
pub fn machine_name(stored: Option<&str>, computer: Option<&str>) -> Option<String> {
    let named = stored.map(str::trim).filter(|name| valid_name(name));
    if let Some(name) = named {
        return Some(name.to_string());
    }
    computer
        .map(|name| name.trim().to_lowercase())
        .filter(|name| !name.is_empty())
}

/// The field's section in Nastavenia.
pub const TITLE_SK: &str = "Počítač v rigu (dcontroller)";
/// The field's label.
pub const LABEL_SK: &str = "Názov počítača";
/// Its hint.
pub const TOOLTIP_SK: &str = "Meno, pod ktorým tento počítač pozná celý rig, napr. resolume-snv: \
     dcontroller podľa neho spája služby jedného počítača. Prázdne = názov počítača vo Windows \
     malými písmenami.";
/// The Slovak refusal of a name the server would refuse.
pub const REFUSAL_SK: &str = "Názov počítača má 1 až 63 znakov: malé písmená bez diakritiky, číslice a pomlčky (nie na kraji)";

/// Why the typed name cannot be saved (`None`: it can; blank takes the
/// computer's own name).
pub fn refusal(typed: &str) -> Option<&'static str> {
    checked(SETTING_RIG_MACHINE_NAME, typed)
        .err()
        .map(|_| REFUSAL_SK)
}

/// What a Nastavenia save sends: the typed name (trimmed) only when it
/// differs from what the page loaded (#229: a tab opened before it changed
/// elsewhere never sends the old one back).
pub fn to_send(loaded: Option<&str>, typed: &str) -> Option<String> {
    let typed = typed.trim();
    (typed != loaded.unwrap_or("").trim()).then(|| typed.to_string())
}

#[cfg(test)]
#[path = "rig_tests.rs"]
mod tests;
