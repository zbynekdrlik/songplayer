//! #380: scrubbing in the shared Player. Pure rules, shared by the page (the
//! bar, its pictures, the keys) and the server (which picture stands where).
//!
//! A file's pictures are [`STRIPS`] JPEGs of [`PICTURES`] small pictures side
//! by side. Strip `s` covers the `s`-th tenth of the file, its picture `p` the
//! `p`-th tenth of that. The length is the audio's, the one the bar shows.

/// The strips of a file.
pub const STRIPS: usize = 10;
/// The pictures side by side in a strip.
pub const PICTURES: usize = 10;
/// The knob's width in CSS pixels (`style.css` `--knob`): its centre runs from
/// half of it to half of it before the bar's end.
pub const KNOB_PX: f64 = 20.0;
/// How far from the knob's centre a finger still takes hold of it.
pub const FINGER_PX: f64 = 22.0;
/// A bar's step.
const STEP_MS: u64 = 1_000;
/// Left / right.
const KEY_MS: i64 = 5_000;

/// Where a position's picture is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub strip: usize,
    pub picture: usize,
}

/// The picture of `position_ms` in a file of `length_ms`; `None` with no
/// length.
pub fn place(position_ms: u64, length_ms: u64) -> Option<Place> {
    let all = (STRIPS * PICTURES) as u64;
    let nth = (position_ms.min(length_ms) * all).checked_div(length_ms)?;
    let nth = nth.min(all - 1) as usize;
    Some(Place {
        strip: nth / PICTURES,
        picture: nth % PICTURES,
    })
}

/// The time picture `at` shows: the middle of its part.
pub fn picture_ms(at: Place, length_ms: u64) -> u64 {
    let nth = (at.strip * PICTURES + at.picture) as u64;
    length_ms * (2 * nth + 1) / (2 * (STRIPS * PICTURES) as u64)
}

/// The strip to ask for next while the bar is held over strip `under`: the
/// nearest one not there yet, the later of two. `None` = all are there.
pub fn next_strip(under: usize, ready: &[bool; STRIPS]) -> Option<usize> {
    (0..STRIPS)
        .rev()
        .filter(|s| !ready[*s])
        .min_by_key(|s| s.abs_diff(under))
}

/// How far `position_ms` is along the bar, 0 to 1.
pub fn along(position_ms: u64, length_ms: u64) -> f64 {
    if length_ms == 0 {
        return 0.0;
    }
    position_ms.min(length_ms) as f64 / length_ms as f64
}

/// The position under `x` on a bar `width` wide (CSS pixels), in whole
/// seconds.
pub fn pointer_ms(x: f64, width: f64, length_ms: u64) -> u64 {
    let run = width - KNOB_PX;
    if run <= 0.0 {
        return 0;
    }
    let along = ((x - KNOB_PX / 2.0) / run).clamp(0.0, 1.0);
    let steps = (along * length_ms as f64 / STEP_MS as f64).round() as u64;
    steps.min(length_ms / STEP_MS) * STEP_MS
}

/// A press at `x`: `Some` distance from the knob's centre when it took hold of
/// the knob (which then must not jump), `None` beside it (the bar jumps there).
pub fn knob_hold(x: f64, width: f64, shown_ms: u64, length_ms: u64, finger: bool) -> Option<f64> {
    let centre = KNOB_PX / 2.0 + along(shown_ms, length_ms) * (width - KNOB_PX);
    let reach = if finger { FINGER_PX } else { KNOB_PX / 2.0 };
    Some(x - centre).filter(|off| off.abs() <= reach)
}

/// What a key does in the Player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAct {
    /// Move by this much.
    Nudge(i64),
    ToStart,
    PlayPause,
    /// The Player's key, held down: it acts once.
    Held,
}

/// The act of `key` (`KeyboardEvent.key`). `elsewhere` = it belongs to
/// something else: a modifier is down, a field has the focus or a dialog is
/// open.
pub fn key_act(key: &str, repeat: bool, elsewhere: bool) -> Option<KeyAct> {
    if elsewhere {
        return None;
    }
    match key {
        "ArrowLeft" => Some(KeyAct::Nudge(-KEY_MS)),
        "ArrowRight" => Some(KeyAct::Nudge(KEY_MS)),
        "Home" | " " if repeat => Some(KeyAct::Held),
        "Home" => Some(KeyAct::ToStart),
        " " => Some(KeyAct::PlayPause),
        _ => None,
    }
}

#[cfg(test)]
#[path = "scrub_tests.rs"]
mod tests;
