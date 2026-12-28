//! What tells one way a phone casts from the other ([`FeedKind`]).

use super::feed::{AUDIO_RATE, IDLE_END_US, UNITS_PER_S, VIDEO_CLOCK};

/// One way a phone casts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeedKind {
    /// The sharer's name on the share's status.
    pub name: &'static str,
    /// The first word of its log lines.
    pub tag: &'static str,
    pub audio_rate: u32,
    /// Nothing for this long ends the session, µs.
    pub idle_end_us: i64,
    /// The clock both RTP times are whole numbers of: a common multiple of
    /// the picture's and the sound's rate.
    pub units_per_s: i64,
}

/// An iPhone / iPad through UxPlay.
pub const AIRPLAY: FeedKind = FeedKind {
    name: "iPhone / iPad (AirPlay)",
    tag: "airplay",
    audio_rate: AUDIO_RATE,
    idle_end_us: IDLE_END_US,
    units_per_s: UNITS_PER_S,
};

impl FeedKind {
    /// Units per tick of the picture's clock.
    pub fn video_units(&self) -> i64 {
        self.units_per_s / VIDEO_CLOCK
    }

    /// Units per tick of the sound's clock.
    pub fn audio_units(&self) -> i64 {
        self.units_per_s / i64::from(self.audio_rate)
    }
}

#[cfg(test)]
#[path = "kind_tests.rs"]
mod tests;
