//! Keeps a phone's sound beside its picture when the phone loses sound
//! without saying so (#364).
//!
//! ScreenStream stamps only its first sound packet by its clock and counts on
//! by packet; frames it threw away while the Wi-Fi stood never show as a hole
//! in the stamps, so every later sound stamp is too old by what was lost. Its
//! pictures are stamped by the clock each. Both streams run through one TCP
//! connection, so a delay on the way holds up both alike.
//!
//! The least delayed packet of each stream over a [`WINDOW_US`] is held
//! against the least delayed one of the whole cast. Sound that was lost shows
//! twice: the two streams' difference changed, and the sound itself came
//! later. A picture that was late (one slide on a still screen, the cast's
//! first one) changes only the difference, and moves nothing.

/// The time one comparison looks at, µs.
pub const WINDOW_US: i64 = 2_000_000;
/// A change up to this is left alone, µs: a picture's encoding time varies.
pub const TOLERANCE_US: i64 = 100_000;

/// A stream's stamps against their arrivals, µs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Best {
    video: i64,
    audio: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lipsync {
    window_from: Option<i64>,
    /// The most a stamp was ahead of its arrival in this window.
    video: Option<i64>,
    audio: Option<i64>,
    /// The picture's of the last window that had one: a still screen sends
    /// none.
    last_video: Option<i64>,
    /// The most of the whole cast, the sound's without our own moves.
    best: Option<Best>,
    /// What the sound was moved in all, never under 0.
    moved: i64,
    /// What the window before this one asked for.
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
        let both = shared(change?, std::mem::replace(&mut self.before, change)?);
        if both.abs() <= TOLERANCE_US {
            return None;
        }
        // measured afresh, on the moved stamps
        self.before = None;
        self.moved += both;
        Some(both)
    }

    /// What this window asks to add to the sound's stamps.
    fn close(&mut self) -> Option<i64> {
        self.last_video = self.video.take().or(self.last_video);
        let audio = self.audio.take()?;
        let video = self.last_video?;
        let best = self.best.get_or_insert(Best { video, audio });
        // both streams better than ever: the phone's clock runs fast, or the
        // cast began in a queue
        let rise = (video - best.video).max(0);
        best.video += rise;
        best.audio += rise.min((audio - best.audio).max(0));
        // the sound's stamps ahead of its best are a move of ours to take
        // back, and beyond that a better best
        best.audio = best.audio.max(audio - self.moved);
        let late = best.audio - audio;
        Some(shared(late, late - (best.video - video)))
    }
}

/// What `a` and `b` both show: the smaller of the two, 0 when they disagree
/// on the direction.
fn shared(a: i64, b: i64) -> i64 {
    if a.signum() == b.signum() {
        a.signum() * a.abs().min(b.abs())
    } else {
        0
    }
}

#[cfg(test)]
#[path = "lipsync_tests.rs"]
mod tests;
