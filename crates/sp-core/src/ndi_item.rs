//! #415: a computer's picture and sound over NDI as an item of a
//! presentation, WASM-safe: its settings, their limits and the Slovak reasons
//! one is refused, shared by the server and the editor.

use serde::{Deserialize, Serialize};

use crate::audio_fx::{GAIN_MAX_DB, GAIN_MIN_DB};

/// The longest name of a source, "COMPUTER (name)".
pub const MAX_SOURCE_CHARS: usize = 200;
/// The most cut off one side, points.
pub const MAX_CROP: u32 = 4_096;
/// What a cut leaves at least, both ways; less, and the whole picture shows.
pub const MIN_LEFT: u32 = 16;

/// An NDI input's settings (V56 `ndi_inputs`); only the source has no default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NdiItem {
    /// The name as the network shows it, "COMPUTER (name)".
    pub source: String,
    /// What is cut off each side, points of the source's picture.
    #[serde(default)]
    pub crop_left: u32,
    #[serde(default)]
    pub crop_top: u32,
    #[serde(default)]
    pub crop_right: u32,
    #[serde(default)]
    pub crop_bottom: u32,
    #[serde(default)]
    pub gain_db: f64,
}

/// Why the settings are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NdiItemError {
    Source,
    Crop,
    Gain,
}

impl NdiItemError {
    /// The API's and the page's text.
    pub fn text(self) -> &'static str {
        match self {
            Self::Source => "Zdroj je meno z NDI siete, najviac 200 znakov.",
            Self::Crop => "Orezanie je 0 až 4096 bodov z každej strany.",
            Self::Gain => "Hlasitosť je −30 až +12 dB.",
        }
    }
}

/// The part of a picture that is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// What stays of `size` between two cuts: from an even point, an even number
/// of them (one colour sample is two points).
fn side(size: u32, before: u32, after: u32) -> Option<(u32, u32)> {
    let from = before.next_multiple_of(2);
    let left = size.checked_sub(from)?.checked_sub(after)? / 2 * 2;
    (left >= MIN_LEFT).then_some((from, left))
}

impl NdiItem {
    /// These settings with the name trimmed, or why they cannot be stored.
    pub fn checked(self) -> Result<Self, NdiItemError> {
        let source = self.source.trim().to_string();
        let chars = source.chars().count();
        if chars == 0 || chars > MAX_SOURCE_CHARS || source.chars().any(char::is_control) {
            return Err(NdiItemError::Source);
        }
        let cuts = [
            self.crop_left,
            self.crop_top,
            self.crop_right,
            self.crop_bottom,
        ];
        if cuts.iter().any(|cut| *cut > MAX_CROP) {
            return Err(NdiItemError::Crop);
        }
        if !(GAIN_MIN_DB..=GAIN_MAX_DB).contains(&self.gain_db) {
            return Err(NdiItemError::Gain);
        }
        Ok(Self { source, ..self })
    }

    /// What is shown of a `width`×`height` picture (both even): the cuts are
    /// for one size, so a smaller picture they leave nothing of shows whole.
    pub fn window(&self, width: u32, height: u32) -> Window {
        let across = side(width, self.crop_left, self.crop_right);
        let down = side(height, self.crop_top, self.crop_bottom);
        let ((x, width), (y, height)) = across.zip(down).unwrap_or(((0, width), (0, height)));
        Window {
            x,
            y,
            width,
            height,
        }
    }
}

/// What an NDI input gives now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shows {
    /// Its computer is not there (yet).
    Waiting,
    Picture,
    /// A picture that is not read (a format of its own).
    Unreadable,
}

/// The NDI input a presentation plays, on its row of `GET
/// /api/v1/ndi/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayingNdi {
    pub item_id: i64,
    pub source: String,
    pub shows: Shows,
}

impl PlayingNdi {
    /// What the dashboard says of it; `None` while its picture is there.
    pub fn note(&self) -> Option<String> {
        let source = &self.source;
        match self.shows {
            Shows::Picture => None,
            Shows::Waiting => Some(format!("Čaká sa na „{source}“ v sieti NDI.")),
            Shows::Unreadable => Some(format!("Obraz z „{source}“ sa nedá prečítať.")),
        }
    }
}

/// The editor's fields as typed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Typed {
    pub source: String,
    pub left: String,
    pub top: String,
    pub right: String,
    pub bottom: String,
    pub gain: String,
}

impl From<&NdiItem> for Typed {
    fn from(item: &NdiItem) -> Self {
        Self {
            source: item.source.clone(),
            left: item.crop_left.to_string(),
            top: item.crop_top.to_string(),
            right: item.crop_right.to_string(),
            bottom: item.crop_bottom.to_string(),
            gain: item.gain_db.to_string(),
        }
    }
}

impl Typed {
    /// The input typed (a decimal comma is read too), or the Slovak reason it
    /// is not saved.
    pub fn item(&self) -> Result<NdiItem, &'static str> {
        let cut = |text: &str| text.trim().parse::<u32>().map_err(|_| NdiItemError::Crop);
        let gain = self.gain.trim().replace(',', ".").replace('−', "-");
        let item = || {
            NdiItem {
                source: self.source.clone(),
                crop_left: cut(&self.left)?,
                crop_top: cut(&self.top)?,
                crop_right: cut(&self.right)?,
                crop_bottom: cut(&self.bottom)?,
                gain_db: gain.parse().map_err(|_| NdiItemError::Gain)?,
            }
            .checked()
        };
        item().map_err(NdiItemError::text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OBS's "alex" on resolume-snv.
    fn alex() -> NdiItem {
        NdiItem {
            source: " ALEX-NB (OBS) ".to_string(),
            crop_left: 139,
            crop_top: 105,
            crop_right: 250,
            crop_bottom: 155,
            gain_db: -3.5,
        }
    }

    #[test]
    fn what_is_stored_and_what_is_refused() {
        assert_eq!(alex().checked().unwrap().source, "ALEX-NB (OBS)");
        let with = |change: fn(&mut NdiItem)| {
            let mut item = alex();
            change(&mut item);
            item.checked().map(|_| ())
        };
        assert_eq!(with(|i| i.source = "x".repeat(200)), Ok(()));
        for change in [
            (|i| i.source = "x".repeat(201)) as fn(&mut NdiItem),
            |i| i.source = "  ".to_string(),
            |i| i.source = "a\nb".to_string(),
        ] {
            assert_eq!(with(change), Err(NdiItemError::Source));
        }
        assert_eq!(with(|i| i.crop_left = 4_096), Ok(()));
        for change in [
            (|i| i.crop_left = 4_097) as fn(&mut NdiItem),
            |i| i.crop_top = 4_097,
            |i| i.crop_right = 4_097,
            |i| i.crop_bottom = 4_097,
        ] {
            assert_eq!(with(change), Err(NdiItemError::Crop));
        }
        assert_eq!(with(|i| i.gain_db = 12.5), Err(NdiItemError::Gain));
        assert_eq!(with(|i| i.gain_db = f64::NAN), Err(NdiItemError::Gain));
    }

    #[test]
    fn a_cut_picture_lies_on_even_points() {
        let of = |item: &NdiItem, w, h| {
            let window = item.window(w, h);
            (window.x, window.y, window.width, window.height)
        };
        assert_eq!(of(&alex(), 1920, 1080), (140, 106, 1530, 818));
        assert_eq!(of(&NdiItem::default(), 1280, 720), (0, 0, 1280, 720));
        // Nothing would be left of a small one, across or down.
        assert_eq!(of(&alex(), 404, 1080), (0, 0, 404, 1080));
        assert_eq!(of(&alex(), 1920, 276), (0, 0, 1920, 276));
        assert_eq!(of(&alex(), 406, 278), (140, 106, 16, 16));
    }

    #[test]
    fn the_operator_reads_why_there_is_no_picture() {
        let of = |shows| {
            let source = "A (b)".to_string();
            let item_id = 3;
            PlayingNdi {
                item_id,
                source,
                shows,
            }
        };
        assert_eq!(of(Shows::Picture).note(), None);
        let waits = of(Shows::Waiting);
        assert_eq!(waits.note().unwrap(), "Čaká sa na „A (b)“ v sieti NDI.");
        let told = serde_json::to_string(&waits).unwrap();
        assert_eq!(told, r#"{"item_id":3,"source":"A (b)","shows":"waiting"}"#);
        let bad = of(Shows::Unreadable).note().unwrap();
        assert_eq!(bad, "Obraz z „A (b)“ sa nedá prečítať.");
    }

    #[test]
    fn the_editor_reads_what_it_shows() {
        let item = alex().checked().unwrap();
        let shown = Typed::from(&item);
        assert_eq!(shown.gain, "-3.5");
        assert_eq!(shown.item(), Ok(item.clone()));
        let comma = Typed {
            gain: " −3,5 ".to_string(),
            ..shown.clone()
        };
        assert_eq!(comma.item(), Ok(item));
        for (typed, why) in [
            (
                Typed {
                    left: "x".into(),
                    ..shown.clone()
                },
                NdiItemError::Crop,
            ),
            (
                Typed {
                    top: "-1".into(),
                    ..shown.clone()
                },
                NdiItemError::Crop,
            ),
            (
                Typed {
                    right: String::new(),
                    ..shown.clone()
                },
                NdiItemError::Crop,
            ),
            (
                Typed {
                    bottom: "1.5".into(),
                    ..shown.clone()
                },
                NdiItemError::Crop,
            ),
            (
                Typed {
                    gain: "hlasno".into(),
                    ..shown.clone()
                },
                NdiItemError::Gain,
            ),
            (
                Typed {
                    source: String::new(),
                    ..shown
                },
                NdiItemError::Source,
            ),
        ] {
            assert_eq!(typed.item(), Err(why.text()));
            assert!(why.text().ends_with('.') && why.text().len() > 20);
        }
    }
}
