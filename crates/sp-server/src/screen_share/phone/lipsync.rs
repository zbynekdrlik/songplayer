//! Keeps a phone's sound beside its picture when the phone loses sound
//! without saying so (#364).
//!
//! ScreenStream stamps only its first sound packet by its clock and counts on
//! by packet; frames it threw away while the Wi-Fi stood never show as a hole
//! in the stamps, so every later sound stamp is too old by what was lost. Its
//! pictures are stamped by the clock each. Both streams run through one TCP
//! connection, so a delay on the way holds up both alike: the least delayed
//! packet of each stream over a [`WINDOW_US`] shows how far apart their
//! stamps are, and a change of that against the cast's first window is sound
//! that was lost (or, going back, a change that was undone).

/// The time one comparison looks at, µs.
pub const WINDOW_US: i64 = 2_000_000;
/// A change up to this is left alone, µs: a picture's encoding time varies.
pub const TOLERANCE_US: i64 = 100_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lipsync {
    window_from: Option<i64>,
    /// The most a stamp was ahead of its arrival in this window.
    video: Option<i64>,
    audio: Option<i64>,
    /// The picture's of the last window that had one: a still screen sends
    /// none.
    last_video: Option<i64>,
    /// The picture's less the sound's in the first window with both.
    first: Option<i64>,
    /// The change the window before this one showed.
    before: Option<i64>,
}

impl Lipsync {
    /// A picture packet whose stamp is `ahead_us` before its arrival.
    pub fn video(&mut self, ahead_us: i64) {
        self.video = self.video.max(Some(ahead_us));
    }

    /// A sound packet; `Some`: what every later sound stamp needs added, µs.
    pub fn audio(&mut self, ahead_us: i64, now_us: i64) -> Option<i64> {
        let from = *self.window_from.get_or_insert(now_us);
        if now_us - from < WINDOW_US {
            self.audio = self.audio.max(Some(ahead_us));
            return None;
        }
        let change = self.close();
        self.window_from = Some(now_us);
        self.audio = Some(ahead_us);
        // two windows in a row, and only what both of them show: one alone
        // may have stood in a queue
        let (now, before) = (change?, std::mem::replace(&mut self.before, change)?);
        let both = if now.signum() == before.signum() {
            now.signum() * now.abs().min(before.abs())
        } else {
            0
        };
        if both.abs() <= TOLERANCE_US {
            return None;
        }
        // measured afresh, on the moved stamps
        self.before = None;
        Some(both)
    }

    /// The change this window shows against the first one.
    fn close(&mut self) -> Option<i64> {
        self.last_video = self.video.take().or(self.last_video);
        let lead = self.last_video? - self.audio.take()?;
        Some(lead - *self.first.get_or_insert(lead))
    }
}

#[cfg(test)]
#[path = "lipsync_tests.rs"]
mod tests;
