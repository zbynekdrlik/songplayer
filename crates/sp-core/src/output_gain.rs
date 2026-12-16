//! #403: a gain per program OUTPUT (the owner's ruling, #403 comment
//! 7768808677): several systems feed from SongPlayer and need slightly
//! different levels, so the level matching lives at each output, never per
//! playlist. Every entry of `audio_outputs` (VBAN / ASIO / Dante) carries its
//! own `gain_db` ([`crate::audio_outputs::OutputEntry::gain_db`]), and NDI
//! `SP-program`'s audio its own node setting, [`SETTING_PROGRAM_NDI_GAIN_DB`].
//! Both act after the program mix and its peak limiter (sp-server
//! `playback/output_gain.rs`). 0 dB (the default) changes nothing.
//!
//! WASM-safe: the dashboard runs the same range check and the same
//! "send only when changed" rule as the server.

/// The lowest gain an output takes, dB.
pub const GAIN_MIN_DB: f64 = -60.0;
/// The highest gain an output takes, dB (a per-output limiter keeps it
/// under the program's ceiling).
pub const GAIN_MAX_DB: f64 = 12.0;

/// The node setting: NDI `SP-program`'s audio gain in dB (`""` = 0 dB).
pub const SETTING_PROGRAM_NDI_GAIN_DB: &str = "program_ndi_gain_db";

/// `db` is a gain an output may take: a finite number of dB within
/// [`GAIN_MIN_DB`] … [`GAIN_MAX_DB`].
pub fn in_range(db: f64) -> bool {
    (GAIN_MIN_DB..=GAIN_MAX_DB).contains(&db)
}

/// The linear factor of `db` (0 dB = exactly 1.0).
pub fn db_to_linear(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// A typed gain as a number of dB: trimmed, a Slovak decimal comma read as
/// a point; `None` when it is no finite number (blank included).
pub fn parse_typed(typed: &str) -> Option<f64> {
    typed
        .trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|g| g.is_finite())
}

/// The stored `program_ndi_gain_db` as a gain: blank, unreadable or not
/// finite = 0 dB; a number outside the range is clamped to it (a value
/// written before the range, never by the checked PATCH).
pub fn gain_db(raw: Option<&str>) -> f64 {
    raw.map(str::trim)
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|g| g.is_finite())
        .map_or(0.0, |g| g.clamp(GAIN_MIN_DB, GAIN_MAX_DB))
}

/// The settings PATCH check: `program_ndi_gain_db` takes `""` (0 dB) or a
/// number of dB within −60 … +12, stored trimmed; anything else is refused
/// with the reason. Every other key passes.
pub fn checked(key: &str, value: &str) -> Result<String, String> {
    if key != SETTING_PROGRAM_NDI_GAIN_DB {
        return Ok(value.to_string());
    }
    let v = value.trim();
    if v.is_empty() {
        return Ok(String::new());
    }
    match v.parse::<f64>() {
        Ok(g) if in_range(g) => Ok(v.to_string()),
        _ => Err(format!(
            "{SETTING_PROGRAM_NDI_GAIN_DB} must be a number of dB from {GAIN_MIN_DB} to {GAIN_MAX_DB}"
        )),
    }
}

/// What the NDI field shows for the stored value (`"0"` when unset).
pub fn shown(raw: Option<&str>) -> String {
    format!("{}", gain_db(raw))
}

/// What a Nastavenia save sends for the NDI gain: the typed number only
/// when it differs from the stored one as a gain. A blank or unreadable field
/// sends NOTHING (#403 review): a number input reports "-", "1e" or "−20" as
/// "", and "" stored is 0 dB, so a stored −20 dB would jump +20 dB. The
/// field refuses it instead ([`refusal`]), and the save is blocked.
pub fn to_send(loaded: Option<&str>, typed: &str) -> Option<String> {
    parse_typed(typed)
        .filter(|g| *g != gain_db(loaded))
        .map(|g| g.to_string())
}

/// The NDI field's Slovak refusal: blank, no number, or out of range.
pub const NDI_REFUSAL_SK: &str = "Zisk zvuku NDI SP-program musí byť číslo od −60 do +12 dB";

/// Why the typed NDI gain cannot be saved, or `None` when it can: the
/// form's save is blocked while it holds (#403 review).
pub fn refusal(typed: &str) -> Option<&'static str> {
    match parse_typed(typed) {
        Some(g) if in_range(g) => None,
        _ => Some(NDI_REFUSAL_SK),
    }
}

/// The Slovak problem text of a gain out of range or no number.
pub const RANGE_SK: &str = "musí byť číslo od −60 do +12 dB";

/// The per-output field's label in "Zvukové výstupy".
pub const OUTPUT_LABEL_SK: &str = "Zisk (dB)";

/// Its hint: what the number is for.
pub const OUTPUT_TOOLTIP_SK: &str = "Úroveň pre systém pripojený na tento výstup (−60 až +12 dB). \
     Platí pre celý program na tomto výstupe, po limitéri; 0 = bez zmeny. Nad 0 dB výstup \
     chráni vlastný limitér.";

/// The NDI field's label.
pub const NDI_LABEL_SK: &str = "Zisk zvuku NDI SP-program (dB)";

/// Its hint.
pub const NDI_TOOLTIP_SK: &str = "Úroveň zvuku programu pre systémy, ktoré berú NDI SP-program \
     (−60 až +12 dB), po limitéri; 0 = bez zmeny. Výstupy VBAN / ASIO / Dante majú svoj zisk \
     v zozname výstupov.";

#[cfg(test)]
#[path = "output_gain_tests.rs"]
mod tests;
