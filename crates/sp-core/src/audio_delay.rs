//! #289 step 4: an output's `delay_ms` — the time from a program block's
//! stamp to its sound leaving the output device (VBAN: its packet leaving the
//! PC). Nothing is added to it: the converter's, the resampler's and the
//! device's own time are inside it, so equal numbers sound together.
//!
//! Until then the number was added to a hidden part (two grid slots, the
//! converter, the device). sp-server `playback/audio_out_seed.rs` moved every
//! stored list over once; an ASIO / Dante entry whose device has not been
//! opened since carries [`crate::audio_outputs::OutputEntry::hand_off_delay`]
//! and plays exactly as before until it is.
//!
//! WASM-safe: the dashboard reads, checks and shows the number with these.

use serde::Serializer;

use crate::audio_outputs::OutputEntry;
use crate::config::SETTING_AUDIO_OUTPUTS;

/// The longest delay, ms: the 2000 of before, with room for what was hidden.
pub const MAX_DELAY_MS: f64 = 2_500.0;
/// A new output's delay, ms: what a new ASIO / Dante output had before
/// (66.7 + the resampler + ~15 of the device), so it sounds with the others.
pub const DEFAULT_DELAY_MS: f64 = 85.0;
/// The Dante latency an entry may set, ms: over the stack's floor at every
/// rate (5 ms), within its rings at 192 kHz (148 ms).
pub const MIN_DANTE_LATENCY_MS: u32 = 6;
pub const MAX_DANTE_LATENCY_MS: u32 = 100;

/// The outputs as older versions keep them, and their low-latency switch:
/// read once by the move and never written, so an older version that runs on
/// this database again plays every output as it did.
pub const LEGACY_AUDIO_OUTPUTS_KEY: &str = "audio_outputs";
pub const LEGACY_LOW_LATENCY_KEY: &str = "audio_low_latency";
/// The first of those as the move read it (`[]` for none): what an older
/// version changed there since is told by it.
pub const MOVED_AUDIO_OUTPUTS_KEY: &str = "audio_outputs_moved";

/// The delay field's hint.
pub const TOOLTIP_SK: &str = "Čas od značky obrazu po chvíľu, keď zvuk opustí výstupné \
     zariadenie (0 až 2500 ms, aj s desatinami). Prevod frekvencie aj samotné zariadenie sú \
     v ňom už započítané: výstupy s rovnakým číslom hrajú naraz.";
/// What a row says while its delay still counts the old way.
pub const HAND_OFF_SK: &str = "číslo platí ešte po starom (navyše k 66,7 ms a zariadeniu) — \
     prepočíta sa samo, keď sa výstup prvýkrát otvorí; čo zadáte vy, platí už po novom";
/// The Dante latency field's label and hint.
pub const DANTE_LATENCY_LABEL_SK: &str = "Latencia Dante (ms)";
const DANTE_LATENCY_TOOLTIP_SK: &str = "Latencia, ktorú zariadenie ohlási prijímačom \
     (6 až 100 ms). Prázdne = predvolená. Oneskorenie výstupu ju už obsahuje, jej zmena preto \
     zvuk posunie len vtedy, keď oneskorenie prestane stačiť — riadok potom ukáže, s koľkými ms \
     výstup hrá.";
const DANTE_LATENCY_LOCKED_SK: &str = "Táto latencia sa dá zmeniť, až keď sa oneskorenie \
     výstupu prepočíta (keď sa prvýkrát otvorí) alebo ho zadáte nanovo — dovtedy by jej zmena \
     posunula zvuk.";

/// The problem texts of a value out of range.
pub const RANGE_EN: &str = "must be a number from 0 to 2500 ms";
pub const RANGE_SK: &str = "musí byť číslo od 0 do 2500 ms";
pub const DANTE_RANGE_EN: &str = "must be a whole number from 6 to 100 ms";
pub const DANTE_RANGE_SK: &str = "musí byť celé číslo od 6 do 100 ms";

/// The settings PATCH check: an older version's keys are refused (a dashboard
/// tab loaded from it saves them), every other key passes.
pub fn checked(key: &str, value: &str) -> Result<String, String> {
    if matches!(key, LEGACY_AUDIO_OUTPUTS_KEY | LEGACY_LOW_LATENCY_KEY) {
        return Err(format!(
            "{key} is kept as it was for older versions of SongPlayer and is not written any more: reload the page (the outputs are in {SETTING_AUDIO_OUTPUTS})"
        ));
    }
    Ok(value.to_string())
}

/// Shorter than the least delay by more than the rounding of a stored one.
const ROUNDING_MS: f64 = 0.01;

/// `ms` is a delay an output takes.
pub fn in_range(ms: f64) -> bool {
    (0.0..=MAX_DELAY_MS).contains(&ms)
}

/// `ms` is a Dante latency an entry may set.
pub fn dante_latency_in_range(ms: u32) -> bool {
    (MIN_DANTE_LATENCY_MS..=MAX_DANTE_LATENCY_MS).contains(&ms)
}

/// serde's default for an absent `delay_ms`.
pub(crate) fn default_delay_ms() -> f64 {
    DEFAULT_DELAY_MS
}

/// A whole delay as an integer (a list written before reads and writes back
/// unchanged, and a version that knows whole ms only can read it).
pub(crate) fn serialize_ms<S: Serializer>(ms: &f64, s: S) -> Result<S::Ok, S::Error> {
    if ms.fract() == 0.0 && in_range(*ms) {
        s.serialize_u32(*ms as u32)
    } else {
        s.serialize_f64(*ms)
    }
}

/// A typed delay: trimmed, a decimal comma read as a point; `None` when it is
/// no finite number.
pub fn parse_typed(typed: &str) -> Option<f64> {
    crate::output_gain::parse_typed(typed)
}

/// The Dante latency field's hint; `hand_off`: the entry's delay still counts
/// the old way, on top of the device, and the field is locked.
pub fn dante_latency_hint_sk(hand_off: bool) -> &'static str {
    if hand_off {
        DANTE_LATENCY_LOCKED_SK
    } else {
        DANTE_LATENCY_TOOLTIP_SK
    }
}

/// The operator typed `ms`: it has today's meaning.
pub fn set_typed(entry: &mut OutputEntry, ms: f64) {
    entry.delay_ms = ms;
    entry.hand_off_delay = false;
}

/// `ms` rounded to a thousandth, no trailing zeros: what the field shows.
pub fn shown(ms: f64) -> String {
    format!("{}", (ms * 1_000.0).round() / 1_000.0)
}

/// `ms` rounded to a tenth with a decimal comma, for a Slovak sentence.
pub fn shown_sk(ms: f64) -> String {
    format!("{}", (ms * 10.0).round() / 10.0).replace('.', ",")
}

/// The delay the output really plays at when `delay_ms` is shorter than its
/// least one (`None`: it plays at `delay_ms`, or the least is not known yet,
/// or the number still counts the old way).
fn plays_at(delay_ms: f64, min_delay_ms: Option<f64>, hand_off: bool) -> Option<f64> {
    min_delay_ms.filter(|min| !hand_off && min - delay_ms > ROUNDING_MS)
}

/// The dashboard's words for a delay the output cannot play.
pub fn plays_later_sk(delay_ms: f64, min_delay_ms: Option<f64>, hand_off: bool) -> Option<String> {
    plays_at(delay_ms, min_delay_ms, hand_off).map(|min| {
        format!(
            "nastavené oneskorenie {} ms je kratšie, než tento výstup dokáže — hrá s {} ms",
            shown_sk(delay_ms),
            shown_sk(min)
        )
    })
}

/// The same for the status's note and the log.
pub fn plays_later(delay_ms: f64, min_delay_ms: Option<f64>, hand_off: bool) -> Option<String> {
    plays_at(delay_ms, min_delay_ms, hand_off).map(|min| {
        format!(
            "delay_ms {} is less than this output can play: it plays at {} ms",
            shown(delay_ms),
            shown(min)
        )
    })
}

#[cfg(test)]
#[path = "audio_delay_tests.rs"]
mod tests;
