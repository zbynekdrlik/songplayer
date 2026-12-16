//! #389: one gain (dB) for every presentation (`kind = presentation`, #362),
//! on top of each one's own volume (#242). The owner's ask at the 12.12.2026
//! event: "potrebujeme mat aj globalny gain pre tie sceny" — the presentation
//! scenes; a new presentation plays at it with no extra step.
//!
//! A node setting, read live by the playlist sound register's 2 s pass
//! (`playlist_fx_profile.rs`) and by a PUT of a presentation's own sound:
//! the register plays own + global, clamped to the volume's limits. Under
//! the `pp` set a presentation that takes PP's copy plays with PP's global
//! gain, the one PP's push carried (#389 review); every other one with this
//! node's. The dashboard's panel keeps showing each presentation's OWN
//! value. 0 dB (the default) changes nothing.

use crate::audio_fx::{GAIN_MAX_DB, GAIN_MIN_DB, PlaylistFx};

/// The node setting: the global presentation gain in dB (`""` = 0 dB).
pub const SETTING_PRESENTATION_GAIN_DB: &str = "presentation_gain_db";

/// The stored value as a gain: blank, unreadable or not finite = 0 dB; a
/// number outside the volume's limits is clamped to them (a value written
/// before the limits, never by the checked PATCH).
pub fn gain_db(raw: Option<&str>) -> f64 {
    raw.map(str::trim)
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|g| g.is_finite())
        .map_or(0.0, |g| g.clamp(GAIN_MIN_DB, GAIN_MAX_DB))
}

/// The settings PATCH check: `presentation_gain_db` takes `""` (0 dB) or a
/// number of dB within the volume's limits (−30 … +12), stored trimmed;
/// anything else is refused with the reason. Every other key passes.
pub fn checked(key: &str, value: &str) -> Result<String, String> {
    if key != SETTING_PRESENTATION_GAIN_DB {
        return Ok(value.to_string());
    }
    let v = value.trim();
    if v.is_empty() {
        return Ok(String::new());
    }
    match v.parse::<f64>() {
        Ok(g) if g.is_finite() && (GAIN_MIN_DB..=GAIN_MAX_DB).contains(&g) => Ok(v.to_string()),
        _ => Err(format!(
            "{SETTING_PRESENTATION_GAIN_DB} must be a number of dB from {GAIN_MIN_DB} to {GAIN_MAX_DB}"
        )),
    }
}

/// A presentation's sound with the global gain: unchanged at 0 dB (the
/// register stays bit-identical), else its own volume + the global one,
/// clamped to the limits; the EQ is never touched.
pub fn with_global(fx: PlaylistFx, global_db: f64) -> PlaylistFx {
    if global_db == 0.0 {
        return fx;
    }
    PlaylistFx {
        gain_db: (fx.gain_db + global_db).clamp(GAIN_MIN_DB, GAIN_MAX_DB),
        ..fx
    }
}

/// Nastavenia's label of the field.
pub const LABEL_SK: &str = "Hlasitosť všetkých prezentácií (dB)";

/// Its tooltip.
pub const TOOLTIP_SK: &str =
    "Pridá sa k vlastnej hlasitosti každej prezentácie, aj novej. 0 = bez zmeny.";

/// What the field shows for the stored value: the gain in dB as a number
/// (`"0"` when unset).
pub fn shown(raw: Option<&str>) -> String {
    format!("{}", gain_db(raw))
}

/// What a Nastavenia save sends: the typed value (trimmed) only when it is
/// a number that differs from the stored one as a gain. A blank or
/// unreadable field sends NOTHING (#403 review): a number input reports "-"
/// or "1e" as "", and "" stored is 0 dB, so a stored −6 dB would jump to
/// 0 dB. The field refuses it instead ([`refusal`]), the save is blocked.
pub fn to_send(loaded: Option<&str>, typed: &str) -> Option<String> {
    let typed = typed.trim();
    typed
        .parse::<f64>()
        .ok()
        .filter(|g| g.is_finite() && *g != gain_db(loaded))
        .map(|_| typed.to_string())
}

/// The field's Slovak refusal: blank, no number, or out of range.
pub const REFUSAL_SK: &str = "Hlasitosť všetkých prezentácií musí byť číslo od −30 do +12 dB";

/// Why the typed gain cannot be saved, or `None` when it can: the form's
/// save is blocked while it holds (#403 review).
pub fn refusal(typed: &str) -> Option<&'static str> {
    match typed.trim().parse::<f64>() {
        Ok(g) if (GAIN_MIN_DB..=GAIN_MAX_DB).contains(&g) => None,
        _ => Some(REFUSAL_SK),
    }
}

#[cfg(test)]
#[path = "presentation_gain_tests.rs"]
mod tests;
