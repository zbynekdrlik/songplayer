//! #317: the hold itself: one step a second over the card (`card.rs`), from
//! the decisions of `hold.rs` and `choice.rs`. No thread, no clock and no
//! log of its own: the instants are parameters and what happened is
//! returned as [`Event`]s, so every step is tested over a scripted card.

use std::time::Instant;

use serde::{Deserialize, Serialize};
use sp_core::gpu_clocks::{GpuClocksState, GpuClocksStatus};

use super::card::{Card, CardError, Clocks, Opened};
use super::choice::{graphics_clock, memory_clock};
use super::hold::{Hold, Reading, Retry, Verdict, Want, Watch, judge};
use super::nvml::reason_names;

/// What the worker is told at each step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inputs {
    /// The setting `gpu_clocks_hold`.
    pub enabled: bool,
    /// Whether any playlist's pipeline plays, on program or off.
    pub playing: bool,
}

/// The clocks this worker fixed, MHz.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Locked {
    pub graphics: Option<u32>,
    pub memory: Option<u32>,
}

/// Why the clocks were freed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FreeWhy {
    /// Nothing has played for ten minutes.
    Idle,
    /// The switch went off.
    SwitchedOff,
    /// SongPlayer ends.
    Exit,
}

/// What a step did, for the log (`mod.rs`): each one INFO or one WARN.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// Both clocks are fixed.
    Held {
        card: String,
        graphics_mhz: u32,
        memory_mhz: u32,
    },
    /// Only the graphics clock is.
    HeldPartly {
        card: String,
        graphics_mhz: u32,
        why: String,
    },
    /// The card refused, or could not be opened.
    Refused { why: String },
    /// No NVIDIA card or driver.
    NoNvidia { why: String },
    /// The driver has the clocks again; `held` = what was fixed (none: a
    /// lock an earlier run or a hand may have left).
    Freed { why: FreeWhy, held: Locked },
    /// The clocks could not be freed.
    FreeFailed { why: String },
    /// The clocks were no longer the fixed ones: set again (told once until
    /// they stood `hold::SETTLED` on the set clocks).
    Moved { set: Locked, read: String },
    /// The card throttles under the fixed graphics clock: left alone.
    Throttled {
        set: Locked,
        read: String,
        reasons: String,
    },
}

/// The hold over the card `open` finds.
pub struct Worker<O> {
    open: O,
    card: Option<Box<dyn Card>>,
    hold: Hold,
    /// When a card that did not open is looked for again.
    reopen: Retry,
    /// When refused clocks are asked for again.
    relock: Retry,
    /// When clocks that could not be freed are freed again.
    refree: Retry,
    /// What this worker fixed, and the watch over it.
    locked: Locked,
    watch: Option<Watch>,
    /// The clocks the card last said it runs at, while something is held.
    running: Option<Clocks>,
    /// The clocks may be fixed and must be freed once they are not wanted:
    /// from a lock of this worker's, or from the switch coming on (an
    /// earlier run that was killed, or a hand, may have left one).
    owed: bool,
    /// What stands in the hold's way while nothing is fixed.
    blocked: Option<GpuClocksState>,
    /// It is the opening of the card that failed (a card that opens lifts
    /// that, never a refusal of its own).
    unopened: bool,
    /// Why (`status.error`).
    error: Option<String>,
    /// The last refusal told, so a retry with the same answer is quiet.
    told: Option<String>,
    /// The last failure to free told.
    told_free: Option<String>,
    status: GpuClocksStatus,
}

impl<O: FnMut() -> Opened> Worker<O> {
    pub fn new(open: O) -> Self {
        Self {
            open,
            card: None,
            hold: Hold::default(),
            reopen: Retry::default(),
            relock: Retry::default(),
            refree: Retry::default(),
            locked: Locked::default(),
            watch: None,
            running: None,
            owed: false,
            blocked: None,
            unopened: false,
            error: None,
            told: None,
            told_free: None,
            status: GpuClocksStatus::default(),
        }
    }

    /// The status after the last step.
    pub fn status(&self) -> &GpuClocksStatus {
        &self.status
    }

    /// Whether the clocks may be fixed and are this worker's to free.
    pub fn owed(&self) -> bool {
        self.owed
    }

    /// The clocks may be fixed by a worker that is gone: this one frees them.
    pub fn owe(&mut self) {
        self.owed = true;
    }

    /// One step at `now` (`now_ms` UTC, for the status).
    pub fn step(&mut self, now: Instant, now_ms: i64, inputs: Inputs) -> Vec<Event> {
        let mut events = Vec::new();
        if inputs.enabled != self.status.enabled {
            self.reopen.reset();
            self.relock.reset();
            self.refree.reset();
            self.told = None;
            self.told_free = None;
            // While the switch is on the clocks are SongPlayer's, a lock it
            // finds included.
            self.owed |= inputs.enabled;
        }
        match self.hold.want(now, inputs.enabled, inputs.playing) {
            Want::Off => {
                self.free(now, FreeWhy::SwitchedOff, &mut events);
                if !self.owed {
                    // Off = nothing of NVML stays open.
                    self.card = None;
                    self.blocked = None;
                    self.error = None;
                }
            }
            Want::Free => {
                self.find_card(now, &mut events);
                self.free(now, FreeWhy::Idle, &mut events);
            }
            Want::Keep => {
                self.find_card(now, &mut events);
                self.check(now, &mut events);
            }
            Want::Hold => {
                if self.locked.memory.is_none() && self.relock.due(now) {
                    self.lock(now, &mut events);
                } else {
                    self.check(now, &mut events);
                }
            }
        }
        self.publish(now_ms, inputs.enabled);
        events
    }

    /// SongPlayer ends: the clocks are freed, whatever waits.
    pub fn stop(&mut self, now: Instant, now_ms: i64) -> Vec<Event> {
        let mut events = Vec::new();
        self.reopen.reset();
        self.refree.reset();
        self.free(now, FreeWhy::Exit, &mut events);
        self.publish(now_ms, self.status.enabled);
        events
    }

    /// The card, looked for when there is none (as often as `reopen`
    /// allows); whether there is one.
    fn find_card(&mut self, now: Instant, events: &mut Vec<Event>) -> bool {
        if self.card.is_some() {
            return true;
        }
        if !self.reopen.due(now) {
            return false;
        }
        let (blocked, why) = match (self.open)() {
            Opened::Card(card) => {
                self.reopen.reset();
                self.card = Some(card);
                if std::mem::take(&mut self.unopened) {
                    self.blocked = None;
                    self.error = None;
                }
                return true;
            }
            Opened::NoNvidia(why) => {
                // No card, no driver: no lock to free either.
                self.owed = false;
                (GpuClocksState::NoNvidia, why)
            }
            Opened::Failed(why) => (GpuClocksState::Refused, why),
        };
        self.reopen.refused(now);
        self.unopened = true;
        self.block(blocked, why, events);
        false
    }

    /// Nothing is fixed, for `why`; told once.
    fn block(&mut self, state: GpuClocksState, why: String, events: &mut Vec<Event>) {
        self.locked = Locked::default();
        self.watch = None;
        self.running = None;
        self.blocked = Some(state);
        self.error = Some(why.clone());
        if self.tell(&why) {
            events.push(if state == GpuClocksState::NoNvidia {
                Event::NoNvidia { why }
            } else {
                Event::Refused { why }
            });
        }
    }

    /// Whether `why` is news (the last refusal told was another one).
    fn tell(&mut self, why: &str) -> bool {
        self.told.replace(why.to_string()).as_deref() != Some(why)
    }

    /// Fix both clocks; a card that refuses only the memory keeps the
    /// graphics clock fixed.
    fn lock(&mut self, now: Instant, events: &mut Vec<Event>) {
        if !self.find_card(now, events) {
            return;
        }
        let Some(card) = self.card.as_mut() else {
            return;
        };
        let name = card.name().to_string();
        let fixed = match fix(card.as_mut()) {
            Ok(fixed) => fixed,
            Err(refused) => {
                self.relock.refused(now);
                self.forget_failed_card(&refused);
                self.block(GpuClocksState::Refused, refused.why().to_string(), events);
                return;
            }
        };
        self.owed = true;
        self.blocked = None;
        match &mut self.watch {
            Some(watch) => watch.set_again(now),
            none => *none = Some(Watch::new(now)),
        }
        let graphics_mhz = fixed.graphics;
        let locked = Locked {
            graphics: Some(graphics_mhz),
            memory: fixed.memory.as_ref().ok().copied(),
        };
        let before = std::mem::replace(&mut self.locked, locked);
        match fixed.memory {
            Ok(memory_mhz) => {
                self.relock.reset();
                self.error = None;
                self.told = None;
                if before != locked {
                    events.push(Event::Held {
                        card: name,
                        graphics_mhz,
                        memory_mhz,
                    });
                }
            }
            Err(why) => {
                self.relock.refused(now);
                self.error = Some(why.clone());
                if self.tell(&why) {
                    events.push(Event::HeldPartly {
                        card: name,
                        graphics_mhz,
                        why,
                    });
                }
            }
        }
    }

    /// Read the fixed clocks (every `hold::READ_EVERY`) and set them again
    /// when they are no longer the fixed ones, ever less often; a card that
    /// throttles is left alone. A card that cannot say its clocks is not
    /// judged (and asked again only a read later); one that fails is opened
    /// anew.
    fn check(&mut self, now: Instant, events: &mut Vec<Event>) {
        let due = self.watch.as_ref().is_some_and(|w| w.due(now));
        if !due || !self.find_card(now, events) {
            return;
        }
        let Some(card) = self.card.as_mut() else {
            return;
        };
        let read = card.clocks();
        if let Err(failed) = &read {
            self.forget_failed_card(failed);
        }
        self.running = read.as_ref().ok().copied();
        let Some(watch) = self.watch.as_mut() else {
            return;
        };
        let (reading, said, reasons) = match read {
            Ok(read) => (
                judge(self.locked.graphics, self.locked.memory, &read),
                format!("{} / {} MHz", read.graphics_mhz, read.memory_mhz),
                read.reasons.unwrap_or_default(),
            ),
            Err(CardError::Unsupported(_)) => {
                watch.skip(now);
                return;
            }
            Err(failed) => (Reading::Off, failed.why().to_string(), 0),
        };
        match watch.read(now, reading) {
            Verdict::Leave => {}
            Verdict::Throttling => events.push(Event::Throttled {
                set: self.locked,
                read: said,
                reasons: reason_names(reasons).join(", "),
            }),
            Verdict::SetAgain { tell } => {
                if tell {
                    events.push(Event::Moved {
                        set: self.locked,
                        read: said,
                    });
                }
                self.lock(now, events);
            }
        }
    }

    /// Give the clocks back to the driver, when a lock may be on.
    fn free(&mut self, now: Instant, why: FreeWhy, events: &mut Vec<Event>) {
        if !self.owed || !self.refree.due(now) || !self.find_card(now, events) {
            return;
        }
        let Some(card) = self.card.as_mut() else {
            return;
        };
        // Both, whatever the first one answers.
        let freed = [card.free_graphics(), card.free_memory()];
        let failed = freed.into_iter().find_map(|answer| match answer {
            // A card without that lock has nothing of it to free.
            Ok(()) | Err(CardError::Unsupported(_)) => None,
            Err(failed) => Some(failed),
        });
        if let Some(failed) = failed {
            self.refree.refused(now);
            self.forget_failed_card(&failed);
            let why = failed.why().to_string();
            self.error = Some(why.clone());
            if self.told_free.replace(why.clone()).as_ref() != Some(&why) {
                events.push(Event::FreeFailed { why });
            }
            return;
        }
        self.owed = false;
        self.refree.reset();
        self.relock.reset();
        self.watch = None;
        self.running = None;
        self.blocked = None;
        self.error = None;
        self.told_free = None;
        events.push(Event::Freed {
            why,
            held: std::mem::take(&mut self.locked),
        });
    }

    /// A card that failed is let go: the next try opens it anew (a driver
    /// reloaded meanwhile knows nothing of the old session).
    fn forget_failed_card(&mut self, error: &CardError) {
        if matches!(error, CardError::Failed(_)) {
            self.card = None;
        }
    }

    /// The status after a step: what is fixed, and whether the card runs
    /// at it (the clocks it last said; `moved` / `throttled` once
    /// `hold::OFF_READS` reads in a row say otherwise).
    fn publish(&mut self, now_ms: i64, enabled: bool) {
        let shown = self.watch.as_ref().and_then(Watch::shown);
        let state = if !enabled {
            GpuClocksState::Off
        } else if self.locked.graphics.is_none() {
            self.blocked.unwrap_or(GpuClocksState::Idle)
        } else {
            match shown {
                Some(Reading::Throttled) => GpuClocksState::Throttled,
                Some(_) => GpuClocksState::Moved,
                None if self.locked.memory.is_some() => GpuClocksState::Held,
                None => GpuClocksState::HeldPartly,
            }
        };
        let running = self.running.filter(|_| self.locked.graphics.is_some());
        let error = match state {
            GpuClocksState::Throttled => {
                let reasons = running.and_then(|c| c.reasons).unwrap_or_default();
                let names = reason_names(reasons).join(", ");
                Some(format!(
                    "the card throttles under the held graphics clock ({names})"
                ))
            }
            GpuClocksState::Moved => Some(
                "the clocks are not the held ones: set again, each time a while later".to_string(),
            ),
            _ => self.error.clone(),
        };
        let since = self.status.since_ms.filter(|_| self.status.state == state);
        self.status = GpuClocksStatus {
            enabled,
            state,
            graphics_mhz: self.locked.graphics,
            memory_mhz: self.locked.memory,
            running_graphics_mhz: running.map(|c| c.graphics_mhz),
            running_memory_mhz: running.map(|c| c.memory_mhz),
            since_ms: Some(since.unwrap_or(now_ms)),
            error,
        };
    }
}

/// What [`fix`] did: the graphics clock fixed, and the memory clock or why
/// the card refused it.
struct Fixed {
    graphics: u32,
    memory: Result<u32, String>,
}

/// Fix `card`'s clocks at the chosen ones, the graphics clock first: the
/// memory clock alone does not stop the stall (measured, 6 of 6), so a card
/// that refuses the graphics lock is left as it is.
fn fix(card: &mut dyn Card) -> Result<Fixed, CardError> {
    let none = |what: &str| CardError::Unsupported(format!("the card lists no {what} clock"));
    let memory = memory_clock(&card.memory_clocks()?).ok_or_else(|| none("memory"))?;
    let listed = card.graphics_clocks(memory)?;
    let max = card.max_graphics()?;
    let graphics = graphics_clock(max, &listed).ok_or_else(|| none("graphics"))?;
    card.lock_graphics(graphics)?;
    let memory = card.lock_memory(memory).map(|()| memory);
    Ok(Fixed {
        graphics,
        memory: memory.map_err(|refused| refused.why().to_string()),
    })
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
