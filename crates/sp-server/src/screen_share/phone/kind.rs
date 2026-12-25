//! What tells one way a phone casts from the other ([`FeedKind`]).

use super::feed::{AUDIO_RATE, IDLE_END_US, UNITS_PER_S, VIDEO_CLOCK};

/// The rate of an Android phone's sound (Opus always decodes to it).
pub const RTSP_AUDIO_RATE: u32 = 48_000;
/// An RTSP phone is gone after this long without a byte from it, µs. A
/// still screen sends no picture, so the silence of a stream ends nothing:
/// the phone's own sign of life every 10 s does the keeping
/// (`rtsp::dialogue::SESSION_TIMEOUT_S`).
pub const RTSP_IDLE_END_US: i64 = 20_000_000;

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
    /// Both streams are KNOWN to be stamped by one clock. Else a stream whose
    /// first stamp does not fit the other's (a sender with a random offset
    /// for each, as ffmpeg) is laid on it by its arrival.
    pub one_clock: bool,
}

/// An iPhone / iPad through UxPlay.
pub const AIRPLAY: FeedKind = FeedKind {
    name: "iPhone / iPad (AirPlay)",
    tag: "airplay",
    audio_rate: AUDIO_RATE,
    idle_end_us: IDLE_END_US,
    units_per_s: UNITS_PER_S,
    one_clock: true,
};

/// An Android phone's app over RTSP. 720 000 = the least common multiple of
/// 90 000 and 48 000.
pub const RTSP: FeedKind = FeedKind {
    name: "Android (RTSP)",
    tag: "rtsp",
    audio_rate: RTSP_AUDIO_RATE,
    idle_end_us: RTSP_IDLE_END_US,
    units_per_s: 720_000,
    one_clock: false,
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
