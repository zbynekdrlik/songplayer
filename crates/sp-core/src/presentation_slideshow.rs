//! #378: a presentation's slideshow, WASM-safe: the settings the server
//! stores and plays by, the page edits in Slovak (owner's ROZHODNUTÉ
//! 11.12.2026: "čas 5s na fotku a fade 1s medzi fotkami a loop").
//!
//! - Off (the default) = exactly what a presentation did before: a photo
//!   stands until the next tap, nothing starts by itself.
//! - On: a photo stands [`Slideshow::slide_ms`], a video or a sound plays to
//!   its end (its #376 end point); then the NEXT item by position plays by
//!   itself ([`next_item`]), crossfading [`Slideshow::fade_ms`] from the last
//!   picture into its first; after the last item the set starts again when
//!   [`Slideshow::looped`], else it stops. Only an item's natural end
//!   advances: a failed item, a stop or a pause never do.

use serde::{Deserialize, Serialize};

/// The shortest time a photo may stand.
pub const MIN_SLIDE_MS: u64 = 1_000;
/// The longest time a photo may stand (1 h).
pub const MAX_SLIDE_MS: u64 = 3_600_000;
/// The longest crossfade between two items.
pub const MAX_SLIDE_FADE_MS: u64 = 5_000;

/// A presentation's slideshow settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slideshow {
    /// The items change by themselves.
    pub on: bool,
    /// How long a photo stands, ms.
    pub slide_ms: u64,
    /// How long one item crossfades into the next, ms (0 = a cut).
    pub fade_ms: u64,
    /// After the last item the first one comes again.
    #[serde(rename = "loop")]
    pub looped: bool,
}

impl Default for Slideshow {
    /// Off, 5 s a photo, a 1 s crossfade, no loop.
    fn default() -> Self {
        Self {
            on: false,
            slide_ms: 5_000,
            fade_ms: 1_000,
            looped: false,
        }
    }
}

/// Why settings are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlideshowError {
    /// The time a photo stands is outside 1 s .. 1 h.
    SlideTime,
    /// The crossfade is over 5 s, or not shorter than the time a photo
    /// stands.
    FadeTime,
}

impl SlideshowError {
    /// The API's text.
    pub fn text(self) -> &'static str {
        match self {
            Self::SlideTime => "a photo stands 1 s to 1 h",
            Self::FadeTime => "the crossfade is at most 5 s and shorter than a photo's time",
        }
    }

    /// The page's text.
    pub fn text_sk(self) -> &'static str {
        match self {
            Self::SlideTime => "Čas na fotku je 1 s až 1 h.",
            Self::FadeTime => "Prelínanie je najviac 5 s a kratšie ako čas na fotku.",
        }
    }
}

impl Slideshow {
    /// These settings, or why they cannot be stored.
    pub fn checked(self) -> Result<Self, SlideshowError> {
        if !(MIN_SLIDE_MS..=MAX_SLIDE_MS).contains(&self.slide_ms) {
            return Err(SlideshowError::SlideTime);
        }
        if self.fade_ms > MAX_SLIDE_FADE_MS || self.fade_ms >= self.slide_ms {
            return Err(SlideshowError::FadeTime);
        }
        Ok(self)
    }

    /// How long a photo stands: the slide time while on, else `until_tap`
    /// (the 2 h a photo stood before #378).
    pub fn photo_ms(&self, until_tap: u64) -> u64 {
        if self.on { self.slide_ms } else { until_tap }
    }

    /// How long an item crossfades in from the picture before it: the
    /// presentation's fade for EVERY switch, a hand tap too (#392: "no hard
    /// cut where a fade is set"); auto advance decides only who switches.
    /// 0 = a cut.
    pub fn crossfade_ms(&self) -> u64 {
        self.fade_ms
    }

    /// #392 gap 2: how long an item crossfades in: its own transition
    /// (`own`), else [`crossfade_ms`](Self::crossfade_ms). While the
    /// slideshow runs, a photo's (`still`) stays shorter than its time, the
    /// rule [`checked`](Self::checked) gives the presentation's fade: a
    /// photo still fading in when it ends hands the next one its raw
    /// picture, a jump (review of release 0.113.0).
    pub fn item_crossfade_ms(&self, own: Option<u64>, still: bool) -> u64 {
        let ms = own.unwrap_or(self.crossfade_ms());
        if still && self.on {
            ms.min(self.slide_ms.saturating_sub(1))
        } else {
            ms
        }
    }
}

/// #392: the "prelínanie" field's tooltip: it is the transition of every
/// switch, a hand tap too.
pub const FADE_TOOLTIP_SK: &str =
    "Prechod medzi položkami pri každom prepnutí, aj ručnom ťuknutí. 0 = strih.";

/// One change made on the page's slideshow row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit<'a> {
    /// "Automaticky prepínať".
    On(bool),
    /// "čas na fotku", as typed (seconds: `5`, `1,5`, `1:30`).
    Slide(&'a str),
    /// "prelínanie", as typed (`0` = a cut).
    Fade(&'a str),
    /// "dookola".
    Loop(bool),
}

/// The page's text for a time it cannot read.
pub const NO_SECONDS_SK: &str = "Zadaj čas v sekundách, napr. 5 alebo 1,5.";

impl Slideshow {
    /// These settings with `edit` made, checked: what the page stores, or
    /// the Slovak reason it stores nothing.
    pub fn edited(self, edit: Edit<'_>) -> Result<Self, &'static str> {
        let typed = |text: &str| crate::presentation_trim::parse_point(text).ok_or(NO_SECONDS_SK);
        let next = match edit {
            Edit::On(on) => Self { on, ..self },
            Edit::Slide(text) => Self {
                slide_ms: typed(text)?,
                ..self
            },
            Edit::Fade(text) => Self {
                fade_ms: typed(text)?,
                ..self
            },
            Edit::Loop(looped) => Self { looped, ..self },
        };
        next.checked().map_err(SlideshowError::text_sk)
    }
}

/// The item after `current` among `items` (ids in their order): the next
/// one, the first again after the last when `looped`, else `None`. `None`
/// too for an item no longer in the list (removed while it played).
pub fn next_item(items: &[i64], current: i64, looped: bool) -> Option<i64> {
    let at = items.iter().position(|id| *id == current)?;
    match items.get(at + 1) {
        Some(next) => Some(*next),
        None if looped => items.first().copied(),
        None => None,
    }
}

/// #392 gap 2: the item row's field for the item's own transition INTO it.
pub const ITEM_TRANSITION_LABEL_SK: &str = "Prechod do položky";

/// Its tooltip.
pub const ITEM_TRANSITION_TOOLTIP_SK: &str = "Ako sa prepne na túto položku: prázdne = podľa prezentácie, 0 = strih, inak prelínanie v sekundách (najviac 5).";

/// What the field shows: the item's own transition in seconds (`0` = a
/// cut), empty with none of its own.
pub fn item_transition_shown(own_ms: Option<u64>) -> String {
    own_ms
        .map(crate::presentation_trim::format_seconds)
        .unwrap_or_default()
}

/// The empty field's placeholder: the presentation's transition it then
/// plays.
pub fn item_transition_placeholder(presentation_ms: u64) -> String {
    match presentation_ms {
        0 => "podľa prezentácie (strih)".to_string(),
        ms => format!(
            "podľa prezentácie ({} s)",
            crate::presentation_trim::format_seconds(ms)
        ),
    }
}

/// The typed field: empty = none of its own (`Ok(None)`), else a time of
/// 0 to 5 s (`1`, `0,5`, `1.5`), or the Slovak reason it is refused.
pub fn item_transition_typed(text: &str) -> Result<Option<u64>, &'static str> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    match crate::presentation_trim::parse_point(text) {
        Some(ms) if ms <= MAX_SLIDE_FADE_MS => Ok(Some(ms)),
        Some(_) => Err("Prechod je najviac 5 sekúnd."),
        None => Err(NO_SECONDS_SK),
    }
}

#[cfg(test)]
#[path = "presentation_slideshow_tests.rs"]
mod tests;
