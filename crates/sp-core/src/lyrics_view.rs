//! #248 Texty: the one filtered table's rules — which state a song's lyrics
//! are in, the state filter, and the counts above the table.

/// The lyrics state a row shows: ★ verified reference text, a base-tier text,
/// or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsState {
    Star,
    Base,
    Missing,
}

impl LyricsState {
    /// A row with no lyrics is `Missing` whatever its reference flag says.
    pub fn of(has_lyrics: bool, reference: bool) -> Self {
        match (has_lyrics, reference) {
            (false, _) => Self::Missing,
            (true, true) => Self::Star,
            (true, false) => Self::Base,
        }
    }
}

/// The table's state filter (the segmented control above it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LyricsFilter {
    #[default]
    All,
    Star,
    Base,
    Missing,
}

impl LyricsFilter {
    pub const ALL: [LyricsFilter; 4] = [Self::All, Self::Star, Self::Base, Self::Missing];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "Všetky",
            Self::Star => "★ overené",
            Self::Base => "základné",
            Self::Missing => "chýba",
        }
    }

    /// The test id of its button.
    pub fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Star => "star",
            Self::Base => "base",
            Self::Missing => "missing",
        }
    }

    pub fn admits(self, state: LyricsState) -> bool {
        match self {
            Self::All => true,
            Self::Star => state == LyricsState::Star,
            Self::Base => state == LyricsState::Base,
            Self::Missing => state == LyricsState::Missing,
        }
    }
}

/// The counts above the table: rows with a text (★ included), ★ rows, rows
/// with none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LyricsCounts {
    pub with_text: usize,
    pub star: usize,
    pub missing: usize,
}

pub fn counts(states: impl IntoIterator<Item = LyricsState>) -> LyricsCounts {
    let mut c = LyricsCounts::default();
    for s in states {
        match s {
            LyricsState::Star => {
                c.with_text += 1;
                c.star += 1;
            }
            LyricsState::Base => c.with_text += 1,
            LyricsState::Missing => c.missing += 1,
        }
    }
    c
}

#[cfg(test)]
#[path = "lyrics_view_tests.rs"]
mod tests;
