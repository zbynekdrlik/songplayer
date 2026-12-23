//! #376: where a presentation item starts and ends (its points), WASM-safe:
//! the server validates and plays them, the decoder ends at them, the page
//! reads and writes them in Slovak. The file itself is never cut.
//!
//! The rule of the end point ([`Trim::end_from`]), one for the decoder and
//! the engine: played from BEFORE it, the item ends there; played (sought,
//! resumed) from it or past it, the item goes on to the file's own end.

use serde::{Deserialize, Serialize};

use crate::fit::Place;
use crate::seek_model::format_position;

/// An item's points in ms of the file; `None` = the file's own start / end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trim {
    #[serde(default)]
    pub start_ms: Option<u64>,
    #[serde(default)]
    pub end_ms: Option<u64>,
}

/// Why points are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimError {
    /// The length is not known (the item is not made yet).
    NoLength,
    /// A point lies outside the file.
    Outside,
    /// The start is not before the end.
    Order,
}

impl TrimError {
    /// The API's text.
    pub fn text(self) -> &'static str {
        match self {
            Self::NoLength => "the item's length is not known yet",
            Self::Outside => "a point lies outside the item",
            Self::Order => "the start must be before the end",
        }
    }

    /// The page's text.
    pub fn text_sk(self) -> &'static str {
        match self {
            Self::NoLength => "Dĺžka položky ešte nie je známa.",
            Self::Outside => "Čas je mimo dĺžky položky.",
            Self::Order => "Začiatok musí byť pred koncom.",
        }
    }
}

impl Trim {
    /// No points: the whole file plays.
    pub fn is_whole(&self) -> bool {
        self.start_ms.is_none() && self.end_ms.is_none()
    }

    /// The points as stored for a file `length_ms` long: a start at 0 and an
    /// end at the length are none.
    pub fn checked(self, length_ms: Option<u64>) -> Result<Self, TrimError> {
        if self.is_whole() {
            return Ok(self);
        }
        let length = length_ms.filter(|l| *l > 0).ok_or(TrimError::NoLength)?;
        let start = self.start_ms.unwrap_or(0);
        let end = self.end_ms.unwrap_or(length);
        if end > length || start >= length {
            return Err(TrimError::Outside);
        }
        if start >= end {
            return Err(TrimError::Order);
        }
        Ok(Self {
            start_ms: Some(start).filter(|s| *s > 0),
            end_ms: Some(end).filter(|e| *e < length),
        })
    }

    /// The end point that ends a play from `position_ms`: `None` with no end
    /// point, and from it or past it (the file's own end then ends it).
    pub fn end_from(&self, position_ms: u64) -> Option<u64> {
        self.end_ms.filter(|end| position_ms < *end)
    }

    /// Where a play from `position_ms` of a file `length_ms` long ends.
    pub fn ends_at(&self, position_ms: u64, length_ms: u64) -> u64 {
        self.end_from(position_ms)
            .map_or(length_ms, |end| end.min(length_ms))
    }

    /// How long the item plays of a file `length_ms` long.
    pub fn played_ms(&self, length_ms: u64) -> u64 {
        self.ends_at(0, length_ms)
            .saturating_sub(self.start_ms.unwrap_or(0))
    }
}

/// #392 gap 5: the item row's choice of a video's end.
pub const END_HOLD_LABEL_SK: &str = "Na konci podržať posledný obrázok";

/// Its tooltip.
pub const END_HOLD_TOOLTIP_SK: &str = "Keď video dohrá a nič ďalšie sa nespustí samo, ostane na stene jeho celý posledný obrázok (zvuk sa stíši) a položka je pozastavená; ▶ ju pustí znova od začiatku. Inak sa stena stmaví.";

/// #392 gap 3: the item row's choice of how its pictures are placed.
pub const PLACE_LABEL_SK: &str = "Prispôsobenie";

/// Its tooltip.
pub const PLACE_TOOLTIP_SK: &str = "Ako sa obraz položky položí na stenu aj na ostatné výstupy: celý (po stranách priehľadné pruhy), vyplní celú plochu a presah sa oreže, alebo sa roztiahne na celú plochu bez zachovania pomeru strán. Zmena platí od ďalšieho spustenia položky.";

/// #392 gap 3 review: the row's note after a saved choice: a picture already
/// on the wall (a paused or looping item too) keeps its mode until the item
/// starts again, as a trim does.
pub const PLACE_NEXT_PLAY_SK: &str = "Prispôsobenie platí od ďalšieho spustenia položky.";

/// #392 gap 3: the modes an item may choose, in the row's order.
pub const ITEM_PLACES: [Place; 3] = [Place::Fit, Place::Fill, Place::Stretch];

/// The refusal of a mode that is none of [`ITEM_PLACES`]' names.
pub const PLACE_REFUSAL: &str = "Prispôsobenie je fit, fill alebo stretch.";

/// #392 gap 3: an item's mode as the API and the store name it (`fit`,
/// `fill`, `stretch`); a song's [`Place::Target`] is no item's and reads as
/// the default `fit`.
pub fn place_name(place: Place) -> &'static str {
    match place {
        Place::Target | Place::Fit => "fit",
        Place::Fill => "fill",
        Place::Stretch => "stretch",
    }
}

/// The mode named `name` ([`place_name`]); `None` for any other text.
pub fn place_of_name(name: &str) -> Option<Place> {
    ITEM_PLACES
        .into_iter()
        .find(|place| place_name(*place) == name)
}

/// The row's option for a mode.
pub fn place_label_sk(place: Place) -> &'static str {
    match place {
        Place::Target | Place::Fit => "Celý obrázok",
        Place::Fill => "Vyplniť (orezať)",
        Place::Stretch => "Roztiahnuť",
    }
}

/// The longest fade an item may have.
pub const MAX_FADE_MS: u64 = 10_000;

/// How an item plays: its points, and how long it fades in at its start and
/// out at its end, picture and sound alike. The default = a song: the whole
/// file, no fade.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Part {
    pub trim: Trim,
    pub fade_ms: u64,
    /// #378: a photo. Its file is one picture and a second of silence, and
    /// the end point is how long that picture stands: the held picture runs
    /// to it wherever the file ends (an item's end point otherwise never
    /// carries it past the file's own end).
    pub still: bool,
    /// #378: the presentation item this is (`None`: a song, or a play that
    /// named none). The slideshow advances from it at its natural end.
    pub item: Option<i64>,
    /// #378: how long this item crossfades in from the picture before it
    /// (the slideshow's fade; 0 = a cut, as always before). The pipeline
    /// also keeps its last picture up after its natural end, so the next
    /// item's crossfade starts from it, never from black.
    pub xfade_ms: u64,
    /// #392 gap 5: at its natural end, when nothing plays next by itself
    /// (any mode but Loop), the item pauses on its last picture instead of
    /// going black; ▶ plays it again. Its picture never fades out
    /// ([`Part::picture_gain`]).
    pub hold_end: bool,
    /// #392 gap 3: how the item's pictures are placed on every output, photo
    /// or video ([`ITEM_PLACES`]); a song's is [`Place::Target`], each
    /// target's own rule.
    pub place: Place,
}

impl Part {
    /// #391: whether a switch INTO this part keeps the picture before it up
    /// (the pacer's bridge) until its own first picture: a presentation
    /// item always (a hand switch is a cut, or the slideshow's crossfade,
    /// never the pre-roll's black between two photos), a song never (its
    /// change keeps the black pre-roll).
    pub fn bridges_a_switch(&self) -> bool {
        self.item.is_some() || self.xfade_ms > 0
    }

    /// The fade's gain (0 = black / silence, 1 = untouched) at `at_ms` of a
    /// play from `from_ms` whose file ends at `file_end_ms`.
    ///
    /// A function of the position alone, so a pause, a resume or a seek
    /// starts no fade of its own. The fade-out ends where this play ends
    /// ([`Trim::ends_at`]); a range shorter than both fades gives each half
    /// of it. A play from before the start point (the operator's seek) has no
    /// fade-in: it would dip to black in the middle of the picture.
    pub fn gain(&self, at_ms: f64, from_ms: u64, file_end_ms: u64) -> f32 {
        self.fade_at(at_ms, from_ms, file_end_ms, true)
    }

    /// The PICTURE's gain: [`gain`](Self::gain), except that an item whose
    /// end holds its last picture never fades its picture out (#392 gap 5
    /// review: the held picture was the fade's near-black last one). Its
    /// fade-in and its sound's fade-out are unchanged.
    pub fn picture_gain(&self, at_ms: f64, from_ms: u64, file_end_ms: u64) -> f32 {
        self.fade_at(at_ms, from_ms, file_end_ms, !self.hold_end)
    }

    fn fade_at(&self, at_ms: f64, from_ms: u64, file_end_ms: u64, fades_out: bool) -> f32 {
        let start = self.trim.start_ms.unwrap_or(0);
        let end = self.trim.ends_at(from_ms, file_end_ms);
        let fade = (self.fade_ms as f64).min(end.saturating_sub(start) as f64 / 2.0);
        if fade <= 0.0 {
            return 1.0;
        }
        let left = if fades_out { end as f64 - at_ms } else { fade };
        let into = if from_ms < start {
            fade
        } else {
            at_ms - start as f64
        };
        (into.min(left) / fade).clamp(0.0, 1.0) as f32
    }
}

/// A fade's length as the page shows it, in seconds (`1`, `0,5`).
pub fn format_seconds(ms: u64) -> String {
    match ms % 1000 / 100 {
        0 => (ms / 1000).to_string(),
        tenth => format!("{},{tenth}", ms / 1000),
    }
}

/// A point as the page shows it: `M:SS`, with its tenth when it has one
/// (`1:02,5`).
pub fn format_point(ms: u64) -> String {
    match ms % 1000 / 100 {
        0 => format_position(ms),
        tenth => format!("{},{tenth}", format_position(ms)),
    }
}

/// A typed time in ms: `SS`, `M:SS` or `H:MM:SS`, with an optional tenth
/// (`1:02,5` or `1:02.5`). `None` = not a time.
pub fn parse_point(text: &str) -> Option<u64> {
    let text = text.trim().replace('.', ",");
    let (clock, tenth) = match text.split_once(',') {
        Some((clock, tenth)) if tenth.len() == 1 => (clock, number(tenth)?),
        Some(_) => return None,
        None => (text.as_str(), 0),
    };
    let parts: Vec<&str> = clock.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut seconds = 0;
    for (i, part) in parts.iter().enumerate() {
        let n = number(part)?;
        // Only the first part may run past 59 ("75" s, "61:01").
        if i > 0 && n > 59 {
            return None;
        }
        seconds = seconds * 60 + n;
    }
    Some(seconds * 1000 + tenth * 100)
}

/// 1 to 5 digits.
fn number(text: &str) -> Option<u64> {
    let digits = text.len() <= 5 && text.bytes().all(|b| b.is_ascii_digit());
    // `parse` refuses the empty text.
    digits.then(|| text.parse().ok()).flatten()
}

/// A tile's length badge: the length that plays, marked when trimmed
/// (`✂ 0:45`); empty for an unknown length.
pub fn tile_length(trim: Trim, length_ms: u64) -> String {
    if length_ms == 0 {
        return String::new();
    }
    let played = format_position(trim.played_ms(length_ms));
    if trim.is_whole() {
        played
    } else {
        format!("✂ {played}")
    }
}

/// A trimmed tile's tooltip: its points and the whole length; `None` when
/// the whole file plays.
pub fn tile_points(trim: Trim, length_ms: u64) -> Option<String> {
    (!trim.is_whole()).then(|| {
        format!(
            "hrá {} – {} z {}",
            format_point(trim.start_ms.unwrap_or(0)),
            format_point(trim.end_ms.unwrap_or(length_ms)),
            format_position(length_ms)
        )
    })
}

#[cfg(test)]
#[path = "presentation_trim_tests.rs"]
mod tests;
