//! What a cast measured of itself (#364): a guest's iPhone comes and goes
//! with nobody at the PC, so the feed writes the numbers into the log, once
//! a minute and at the cast's end.
//!
//! - `*_ahead_ms`: a stamp less its arrival, per stream. The means' change
//!   over the minutes is the phone's clock against this PC's; the picture's
//!   mean less the sound's (`lead_ms`) is how much later the sound arrives.
//! - `*_quiet_ms`: the longest time without a packet.
//! - `sound_ppm`: the phone's sound clock against its own stamps, over a
//!   stretch of sound with no hole.

use tracing::info;

/// The time between two lines, µs.
pub const LINE_US: i64 = 60_000_000;

/// One stream's packets over a time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamTally {
    pub packets: i64,
    pub least_us: i64,
    pub most_us: i64,
    sum_us: i64,
    last_at: Option<i64>,
    pub quiet_us: i64,
}

impl StreamTally {
    fn note(&mut self, ahead_us: i64, now_us: i64) {
        if self.packets == 0 {
            (self.least_us, self.most_us) = (ahead_us, ahead_us);
        }
        self.packets += 1;
        self.least_us = self.least_us.min(ahead_us);
        self.most_us = self.most_us.max(ahead_us);
        self.sum_us += ahead_us;
        self.quiet_us = self.quiet_us_at(now_us);
        self.last_at = Some(now_us);
    }

    /// The longest time without a packet, the one still running included.
    fn quiet_us_at(&self, now_us: i64) -> i64 {
        self.last_at.map_or(0, |t| (now_us - t).max(self.quiet_us))
    }

    /// The mean of stamp − arrival, µs (`None` with no packet).
    pub fn mean_us(&self) -> Option<i64> {
        self.sum_us.checked_div(self.packets)
    }

    /// The same stream, counted from here on (a silence runs on).
    fn next_line(&self) -> Self {
        Self {
            last_at: self.last_at,
            ..Self::default()
        }
    }
}

/// Both streams over a time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub from_us: i64,
    pub video: StreamTally,
    pub audio: StreamTally,
}

impl Span {
    /// How much later than the picture the sound arrives, µs.
    pub fn lead_us(&self) -> Option<i64> {
        Some(self.video.mean_us()? - self.audio.mean_us()?)
    }
}

/// The feed's losses at one moment; every line names what the cast added
/// since its start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Losses {
    pub filled_frames: u64,
    pub stale_frames: u64,
    pub lost_packets: u64,
    pub relays: u64,
}

/// One cast.
#[derive(Clone, Copy, Debug, Default)]
pub struct CastTally {
    pub cast: Span,
    pub line: Span,
    before: Losses,
    /// The unbroken sound: its first stamp, µs, and the frames since it.
    run: Option<(i64, i64)>,
    /// `(sound − stamps, length)` of the unbroken sound, µs.
    drift: (i64, i64),
}

impl CastTally {
    pub fn start(now_us: i64, before: Losses) -> Self {
        let span = Span {
            from_us: now_us,
            ..Span::default()
        };
        Self {
            cast: span,
            line: span,
            before,
            ..Self::default()
        }
    }

    pub fn video(&mut self, stamp_us: i64, now_us: i64) {
        self.cast.video.note(stamp_us - now_us, now_us);
        self.line.video.note(stamp_us - now_us, now_us);
    }

    pub fn audio(&mut self, stamp_us: i64, now_us: i64) {
        self.cast.audio.note(stamp_us - now_us, now_us);
        self.line.audio.note(stamp_us - now_us, now_us);
    }

    /// `frames` of sound stamped `stamp_us`; `joined`: they follow the
    /// frames before them.
    pub fn sound(&mut self, stamp_us: i64, frames: i64, rate: i64, joined: bool) {
        let (first, before) = match self.run {
            Some(run) if joined => run,
            _ => (stamp_us, 0),
        };
        let length = stamp_us - first;
        self.drift = (before * 1_000_000 / rate - length, length);
        self.run = Some((first, before + frames));
    }

    /// The phone's sound clock against its stamps, ppm: more than 0 when it
    /// makes more frames than the stamps say. `None` under 10 s of unbroken
    /// sound, where one tick of a stamp would read as a drift.
    pub fn sound_ppm(&self) -> Option<i64> {
        let (ahead, length) = self.drift;
        (length >= 10_000_000).then(|| ahead * 1_000_000 / length)
    }

    /// The minute's line, once it is over.
    pub fn tick(&mut self, now_us: i64, losses: Losses) {
        if now_us - self.line.from_us < LINE_US {
            return;
        }
        self.log("a minute of the cast", &self.line, now_us, losses);
        self.line = Span {
            from_us: now_us,
            video: self.line.video.next_line(),
            audio: self.line.audio.next_line(),
        };
    }

    /// The whole cast's line.
    pub fn end(&self, now_us: i64, losses: Losses) {
        self.log("the whole cast", &self.cast, now_us, losses);
    }

    fn log(&self, what: &str, s: &Span, now_us: i64, losses: Losses) {
        let ms = |us: i64| us as f64 / 1000.0;
        let ahead = |t: &StreamTally| t.mean_us().map(|m| [t.least_us, m, t.most_us].map(ms));
        info!(
            seconds = (now_us - s.from_us) / 1_000_000,
            video_packets = s.video.packets,
            audio_packets = s.audio.packets,
            video_ahead_ms = ?ahead(&s.video),
            audio_ahead_ms = ?ahead(&s.audio),
            lead_ms = ?s.lead_us().map(ms),
            video_quiet_ms = ms(s.video.quiet_us_at(now_us)),
            audio_quiet_ms = ms(s.audio.quiet_us_at(now_us)),
            sound_ppm = ?self.sound_ppm(),
            filled_frames = losses.filled_frames - self.before.filled_frames,
            stale_frames = losses.stale_frames - self.before.stale_frames,
            lost_packets = losses.lost_packets - self.before.lost_packets,
            relays = losses.relays - self.before.relays,
            "airplay: measured, {what}"
        );
    }
}

#[cfg(test)]
#[path = "tally_tests.rs"]
mod tests;
