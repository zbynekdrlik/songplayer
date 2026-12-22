//! #317: when the clocks are held, freed, tried again and set again (pure:
//! every instant is a parameter).

use std::time::{Duration, Instant};

use super::card::Clocks;
use super::nvml::throttles;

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

/// How long after they were set clocks that left the set ones are set again
/// the first time; doubled after each re-apply, up to [`REAPPLY_MAX`]: a card
/// that keeps them elsewhere is asked ever less often, never every minute
/// for hours.
pub const REAPPLY_FIRST: Duration = Duration::from_secs(60);

/// The longest wait between two re-applies.
pub const REAPPLY_MAX: Duration = Duration::from_secs(3600);

/// How long the clocks must read as set, without a break, before a new move
/// is told again and the re-apply's wait starts over at [`REAPPLY_FIRST`]:
/// a card that hovers around the set clocks is told once.
pub const SETTLED: Duration = Duration::from_secs(600);

/// How long the helper may take for an answer before its driver call counts
/// as hung (`link.rs`: it is killed, one WARN, `status.error`).
pub const HUNG_AFTER: Duration = Duration::from_secs(10);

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

/// What one read of the held clocks says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// They are the set ones (within [`TOLERANCE_MHZ`]).
    On,
    /// The graphics clock lies under the set one and the card says why: a
    /// power cap, a slowdown, heat or a power brake. No program freed the
    /// lock; setting it again changes nothing, so it is left alone.
    Throttled,
    /// Anything else: another program freed them, or the read failed.
    Off,
}

/// What `read` says of the clocks set at `graphics` / `memory` (a clock not
/// set is not judged). A low memory clock is never a throttle: the reasons
/// NVML gives limit the graphics clock.
pub fn judge(graphics: Option<u32>, memory: Option<u32>, read: &Clocks) -> Reading {
    if memory.is_some_and(|set| !same_clock(set, read.memory_mhz)) {
        return Reading::Off;
    }
    let off = graphics.filter(|&set| !same_clock(set, read.graphics_mhz));
    let Some(set) = off else {
        return Reading::On;
    };
    let below = set.saturating_sub(read.graphics_mhz) > 0;
    if below && read.reasons.is_some_and(throttles) {
        Reading::Throttled
    } else {
        Reading::Off
    }
}

/// What a read of the held clocks asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing: they are as set, not yet off for long enough, or the wait
    /// since the last set is not over.
    Leave,
    /// Set them again; `tell` = the first move since they last stood
    /// [`SETTLED`] on the set clocks.
    SetAgain { tell: bool },
    /// The card throttles ([`OFF_READS`] reads in a row off the set clocks,
    /// the last one a throttle): left alone. Said once, again only after
    /// [`SETTLED`] on the set clocks.
    Throttling,
}

/// Watches the held clocks: another program that frees them, a card that
/// throttles.
#[derive(Debug)]
pub struct Watch {
    /// When they were last set.
    set_at: Instant,
    /// When they were last read, or a read was given up (at first: set).
    read_at: Instant,
    /// The last reading, and how many reads in a row were off the set
    /// clocks (freed or throttled).
    last: Reading,
    run: u32,
    /// Since when the reads say the set clocks, without a break.
    on_since: Option<Instant>,
    /// How long after a set they may be set again.
    wait: Duration,
    /// A move, a throttle was told since they last stood [`SETTLED`].
    told_move: bool,
    told_throttle: bool,
}

impl Watch {
    /// The clocks were set at `now`.
    pub fn new(now: Instant) -> Self {
        Self {
            set_at: now,
            read_at: now,
            last: Reading::On,
            run: 0,
            on_since: None,
            wait: REAPPLY_FIRST,
            told_move: false,
            told_throttle: false,
        }
    }

    /// Whether a read is due at `now`.
    pub fn due(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.read_at) >= READ_EVERY
    }

    /// A read at `now` the card could not answer (it cannot say its
    /// clocks): the next one is due [`READ_EVERY`] later, never at once.
    pub fn skip(&mut self, now: Instant) {
        self.read_at = now;
    }

    /// The clocks read at `now` said `reading`.
    pub fn read(&mut self, now: Instant, reading: Reading) -> Verdict {
        self.read_at = now;
        self.last = reading;
        match reading {
            Reading::On => {
                self.run = 0;
                let since = *self.on_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= SETTLED {
                    self.wait = REAPPLY_FIRST;
                    self.told_move = false;
                    self.told_throttle = false;
                }
                Verdict::Leave
            }
            Reading::Throttled => {
                self.run = self.run.saturating_add(1);
                self.on_since = None;
                if self.run >= OFF_READS && !std::mem::replace(&mut self.told_throttle, true) {
                    Verdict::Throttling
                } else {
                    Verdict::Leave
                }
            }
            Reading::Off => {
                self.run = self.run.saturating_add(1);
                self.on_since = None;
                let rested = now.saturating_duration_since(self.set_at) >= self.wait;
                if self.run < OFF_READS || !rested {
                    return Verdict::Leave;
                }
                let tell = !std::mem::replace(&mut self.told_move, true);
                Verdict::SetAgain { tell }
            }
        }
    }

    /// What the reads show: `None` while the clocks read as set, or are not
    /// yet off for [`OFF_READS`] reads in a row; else the last reading.
    pub fn shown(&self) -> Option<Reading> {
        (self.run >= OFF_READS).then_some(self.last)
    }

    /// The clocks were set again at `now`: the next re-apply waits twice as
    /// long as this one did, at most [`REAPPLY_MAX`].
    pub fn set_again(&mut self, now: Instant) {
        self.set_at = now;
        self.read_at = now;
        self.wait = (self.wait * 2).min(REAPPLY_MAX);
    }
}

/// What the helper looks like to SongPlayer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stall {
    /// Its last answer is recent.
    Fine,
    /// Its step has taken longer than the bound: a driver call that does not
    /// return; `tell` = the first check that saw it.
    Hung { tell: bool },
    /// It answered again after a hung call.
    Back,
}

/// Follows the age of the helper's last answer.
#[derive(Debug, Default)]
pub struct StallWatch {
    hung: bool,
}

impl StallWatch {
    /// The last answer is `age` old; one may take `bound`.
    pub fn check(&mut self, age: Duration, bound: Duration) -> Stall {
        let hung = age > bound;
        match (std::mem::replace(&mut self.hung, hung), hung) {
            (was, true) => Stall::Hung { tell: !was },
            (true, false) => Stall::Back,
            (false, false) => Stall::Fine,
        }
    }
}

/// Whether a read clock is the set one ([`TOLERANCE_MHZ`]).
pub fn same_clock(set_mhz: u32, read_mhz: u32) -> bool {
    set_mhz.abs_diff(read_mhz) <= TOLERANCE_MHZ
}

#[cfg(test)]
#[path = "hold_tests.rs"]
mod tests;
