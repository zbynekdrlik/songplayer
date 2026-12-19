//! #317: when the clocks are held, freed, tried again and set again (pure:
//! every instant is a parameter).

use std::time::{Duration, Instant};

/// How long the clocks stay held after the last pipeline stopped playing:
/// an operator's pause or a change of playlist never frees them, an evening
/// with nothing playing does.
pub const RELEASE_AFTER: Duration = Duration::from_secs(600);

/// How long after a refusal the card is asked again the first time; doubled
/// after each further one, up to [`RETRY_MAX`].
pub const RETRY_FIRST: Duration = Duration::from_secs(60);

/// The longest wait between two asks.
pub const RETRY_MAX: Duration = Duration::from_secs(3600);

/// How often the current clocks are read while they are held.
pub const READ_EVERY: Duration = Duration::from_secs(10);

/// How many reads in a row must be off the set clocks before they are set
/// again: one sample can fall into a change of the card's state.
pub const OFF_READS: u32 = 3;

/// The clocks are set again at most this often.
pub const REAPPLY_EVERY: Duration = Duration::from_secs(60);

/// How far a read may lie from the set clock and still be it, MHz: NVIDIA's
/// graphics clocks come in steps of 15, and NVML says a current clock may
/// differ from its nominal one by a few MHz.
pub const TOLERANCE_MHZ: u32 = 45;

/// What is wanted of the clocks now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// The switch is off: free.
    Off,
    /// A pipeline plays: held.
    Hold,
    /// Nothing plays, for less than [`RELEASE_AFTER`]: what is held stays,
    /// nothing new is taken.
    Keep,
    /// Nothing has played for [`RELEASE_AFTER`]: free.
    Free,
}

/// Whether the clocks are wanted, from the switch and from what plays.
#[derive(Debug, Default)]
pub struct Hold {
    /// When a pipeline last played, or the switch came on.
    active: Option<Instant>,
}

impl Hold {
    /// What is wanted at `now`.
    pub fn want(&mut self, now: Instant, enabled: bool, playing: bool) -> Want {
        if !enabled {
            self.active = None;
            return Want::Off;
        }
        if playing {
            self.active = Some(now);
            return Want::Hold;
        }
        let active = *self.active.get_or_insert(now);
        if now.saturating_duration_since(active) < RELEASE_AFTER {
            Want::Keep
        } else {
            Want::Free
        }
    }
}

/// When something the card refused is tried again.
#[derive(Debug, Default)]
pub struct Retry {
    /// The wait set after the last refusal and when it ends; `None` = the
    /// next try is due now.
    wait: Option<(Duration, Instant)>,
}

impl Retry {
    /// Whether a try is due at `now`.
    pub fn due(&self, now: Instant) -> bool {
        self.wait.is_none_or(|(_, until)| now >= until)
    }

    /// A try at `now` was refused: the next one [`RETRY_FIRST`] later, then
    /// twice as long as before, at most [`RETRY_MAX`].
    pub fn refused(&mut self, now: Instant) {
        let wait = self
            .wait
            .map_or(RETRY_FIRST, |(last, _)| (last * 2).min(RETRY_MAX));
        self.wait = Some((wait, now + wait));
    }

    /// A try took: the next refusal starts anew.
    pub fn reset(&mut self) {
        self.wait = None;
    }
}

/// What a read of the held clocks asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing: they are as set, or not yet off for long enough.
    Leave,
    /// Set them again; `tell` = the first time since they last read as set.
    SetAgain { tell: bool },
}

/// Watches the held clocks for another program that frees them.
#[derive(Debug)]
pub struct Watch {
    /// When they were last set.
    set_at: Instant,
    /// When they were last read (at first: set).
    read_at: Instant,
    /// Reads off the set clocks, in a row.
    off: u32,
    /// The move was told.
    told: bool,
}

impl Watch {
    /// The clocks were set at `now`.
    pub fn new(now: Instant) -> Self {
        Self {
            set_at: now,
            read_at: now,
            off: 0,
            told: false,
        }
    }

    /// Whether a read is due at `now`.
    pub fn due(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.read_at) >= READ_EVERY
    }

    /// The clocks read at `now` were as set (`on`) or not.
    pub fn read(&mut self, now: Instant, on: bool) -> Verdict {
        self.read_at = now;
        if on {
            self.off = 0;
            self.told = false;
            return Verdict::Leave;
        }
        self.off = self.off.saturating_add(1);
        let rested = now.saturating_duration_since(self.set_at) >= REAPPLY_EVERY;
        if self.off < OFF_READS || !rested {
            return Verdict::Leave;
        }
        let tell = !std::mem::replace(&mut self.told, true);
        Verdict::SetAgain { tell }
    }

    /// The clocks were set again at `now`.
    pub fn set_again(&mut self, now: Instant) {
        self.set_at = now;
        self.read_at = now;
        self.off = 0;
    }
}

/// Whether a read clock is the set one ([`TOLERANCE_MHZ`]).
pub fn same_clock(set_mhz: u32, read_mhz: u32) -> bool {
    set_mhz.abs_diff(read_mhz) <= TOLERANCE_MHZ
}

#[cfg(test)]
#[path = "hold_tests.rs"]
mod tests;
