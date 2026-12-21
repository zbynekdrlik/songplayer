//! #317: the hold over a scripted card, one step a second on an injected
//! clock.

use std::time::{Duration, Instant};

use sp_core::gpu_clocks::GpuClocksState::{
    self, Held, HeldPartly, Idle, Moved, NoNvidia, Off, Refused, Throttled,
};

use super::{Event, FreeWhy, Inputs, Locked, Worker};
use crate::playback::gpu_clocks::card::{CardError, Opened};
use crate::playback::gpu_clocks::fake::Fake;
use crate::playback::gpu_clocks::nvml::SW_POWER_CAP;

const PLAYING: Inputs = Inputs {
    enabled: true,
    playing: true,
};
const QUIET: Inputs = Inputs {
    enabled: true,
    playing: false,
};
const SWITCHED_OFF: Inputs = Inputs {
    enabled: false,
    playing: true,
};
const BOTH: Locked = Locked {
    graphics: Some(1785),
    memory: Some(9501),
};

/// The worker on a test clock that starts at second 0 (UTC ms 1 000 000).
struct Rig {
    worker: Worker<Box<dyn FnMut() -> Opened>>,
    t0: Instant,
    secs: u64,
    events: Vec<(u64, Event)>,
}

impl Rig {
    fn new(fake: &Fake) -> Self {
        Self {
            worker: Worker::new(Box::new(fake.opener())),
            t0: Instant::now(),
            secs: 0,
            events: Vec::new(),
        }
    }

    /// One step at second `secs`.
    fn at(&mut self, secs: u64, inputs: Inputs) -> Vec<Event> {
        self.secs = secs;
        let now = self.t0 + Duration::from_secs(secs);
        let events = self.worker.step(now, ms(secs), inputs);
        self.events.extend(events.iter().map(|e| (secs, e.clone())));
        events
    }

    /// A step a second up to and with second `until`; what they told.
    fn run(&mut self, until: u64, inputs: Inputs) -> Vec<(u64, Event)> {
        let from = self.events.len();
        for secs in self.secs + 1..=until {
            self.at(secs, inputs);
        }
        self.events[from..].to_vec()
    }

    fn state(&self) -> GpuClocksState {
        self.worker.status().state
    }

    fn error(&self) -> Option<&str> {
        self.worker.status().error.as_deref()
    }

    /// The clocks the status says the card runs at.
    fn running(&self) -> (Option<u32>, Option<u32>) {
        let s = self.worker.status();
        (s.running_graphics_mhz, s.running_memory_mhz)
    }

    /// `(state, graphics, memory, since)` of the status.
    fn shown(&self) -> (GpuClocksState, Option<u32>, Option<u32>, Option<i64>) {
        let s = self.worker.status();
        (s.state, s.graphics_mhz, s.memory_mhz, s.since_ms)
    }
}

fn ms(secs: u64) -> i64 {
    1_000_000 + i64::try_from(secs).unwrap() * 1000
}

fn failed(why: &str) -> CardError {
    CardError::Failed(why.to_string())
}

fn unsupported(why: &str) -> CardError {
    CardError::Unsupported(why.to_string())
}

fn held() -> Event {
    Event::Held {
        card: "RTX".to_string(),
        graphics_mhz: 1785,
        memory_mhz: 9501,
    }
}

fn refused(why: &str) -> Event {
    Event::Refused {
        why: why.to_string(),
    }
}

#[test]
fn the_clocks_are_fixed_from_the_first_play_and_freed_ten_minutes_after_the_last() {
    let fake = Fake::rtx();
    let mut rig = Rig::new(&fake);
    assert_eq!(rig.at(0, QUIET), []);
    assert_eq!(rig.shown(), (Idle, None, None, Some(ms(0))));
    assert!(fake.calls().is_empty(), "nothing plays: nothing is set");

    assert_eq!(rig.at(5, PLAYING), [held()]);
    assert_eq!(fake.calls(), ["graphics 1785", "memory 9501"]);
    assert_eq!(
        fake.script().asked_at,
        Some(9501),
        "the graphics clocks of the held memory clock"
    );
    assert_eq!(rig.shown(), (Held, Some(1785), Some(9501), Some(ms(5))));
    assert!(rig.worker.status().enabled);

    // An hour of playing sets nothing again and says nothing.
    assert_eq!(rig.run(3600, PLAYING), []);
    assert!(fake.calls().is_empty());
    assert_eq!(rig.shown(), (Held, Some(1785), Some(9501), Some(ms(5))));

    // The last song ended at 3600 s.
    assert_eq!(rig.run(4199, QUIET), []);
    assert_eq!(rig.state(), Held);
    let freed = Event::Freed {
        why: FreeWhy::Idle,
        held: BOTH,
    };
    assert_eq!(rig.at(4200, QUIET), [freed]);
    assert_eq!(fake.calls(), ["free graphics", "free memory"]);
    assert_eq!(rig.shown(), (Idle, None, None, Some(ms(4200))));

    // Freed once; the next play fixes them again.
    assert_eq!(rig.run(5000, QUIET), []);
    assert!(fake.calls().is_empty());
    assert_eq!(rig.at(5001, PLAYING), [held()]);
    assert_eq!(rig.state(), Held);
}

/// A killed run leaves the clocks fixed: with nothing playing the next one
/// frees them ten minutes after its start.
#[test]
fn a_lock_an_earlier_run_left_is_freed_ten_minutes_after_the_start() {
    let fake = Fake::rtx();
    fake.script().graphics_lock = Some(1800);
    fake.script().memory_lock = Some(9501);
    let mut rig = Rig::new(&fake);
    rig.at(0, QUIET);
    assert_eq!(rig.run(599, QUIET), []);
    assert_eq!(fake.script().graphics_lock, Some(1800));
    let freed = Event::Freed {
        why: FreeWhy::Idle,
        held: Locked::default(),
    };
    assert_eq!(rig.at(600, QUIET), [freed]);
    assert_eq!(fake.script().graphics_lock, None);
    assert_eq!(fake.script().memory_lock, None);
}

#[test]
fn the_switch_off_frees_the_clocks_at_once_and_lets_the_card_go() {
    let fake = Fake::rtx();
    let mut rig = Rig::new(&fake);
    rig.at(0, PLAYING);
    assert_eq!(fake.script().open_now, 1);
    fake.calls();
    let freed = Event::Freed {
        why: FreeWhy::SwitchedOff,
        held: BOTH,
    };
    assert_eq!(rig.at(1, SWITCHED_OFF), [freed]);
    assert_eq!(fake.calls(), ["free graphics", "free memory"]);
    assert_eq!(rig.shown(), (Off, None, None, Some(ms(1))));
    assert!(!rig.worker.status().enabled);
    assert_eq!(fake.script().open_now, 0);
    assert_eq!(rig.run(700, SWITCHED_OFF), []);
    assert_eq!(fake.script().opened, 1, "off = the card is not looked for");
    assert_eq!(rig.at(701, PLAYING), [held()]);
}

/// With the switch off from the start the clocks are the operator's: a lock
/// made by hand is never touched, not even at the exit.
#[test]
fn with_the_switch_off_a_lock_made_by_hand_stays() {
    let fake = Fake::rtx();
    fake.script().graphics_lock = Some(1800);
    let mut rig = Rig::new(&fake);
    assert_eq!(rig.at(0, SWITCHED_OFF), []);
    assert_eq!(rig.run(1300, SWITCHED_OFF), []);
    assert_eq!(rig.worker.stop(rig.t0, ms(1300)), []);
    assert_eq!(fake.script().graphics_lock, Some(1800));
    assert_eq!(fake.script().opened, 0);
    assert_eq!(rig.shown(), (Off, None, None, Some(ms(0))));
}

#[test]
fn the_exit_frees_the_clocks() {
    let fake = Fake::rtx();
    let mut rig = Rig::new(&fake);
    rig.at(0, PLAYING);
    fake.calls();
    let now = rig.t0 + Duration::from_secs(1);
    let freed = Event::Freed {
        why: FreeWhy::Exit,
        held: BOTH,
    };
    assert_eq!(rig.worker.stop(now, ms(1)), [freed]);
    assert_eq!(fake.calls(), ["free graphics", "free memory"]);
    assert_eq!(rig.shown(), (Idle, None, None, Some(ms(1))));
}

/// The exit waits for no retry: a card that failed to free a moment ago is
/// asked once more.
#[test]
fn the_exit_asks_again_whatever_waits() {
    let fake = Fake::rtx();
    let mut rig = Rig::new(&fake);
    rig.at(0, PLAYING);
    fake.refuse("free_graphics", failed("busy"));
    rig.at(1, SWITCHED_OFF);
    rig.at(2, PLAYING);
    rig.at(603, QUIET);
    assert_eq!(rig.error(), Some("busy"));
    fake.allow("free_graphics");
    let now = rig.t0 + Duration::from_secs(604);
    rig.worker.stop(now, ms(604));
    assert_eq!(fake.script().graphics_lock, None);
    assert_eq!(rig.error(), None);
}

/// A card that refuses the graphics lock is left as it is (the memory alone
/// does not help), told once, and asked again after 1, 2, 4 … min.
#[test]
fn a_refused_card_is_told_once_and_asked_again_with_growing_waits() {
    let fake = Fake::rtx();
    fake.refuse("lock_graphics", failed("no permission"));
    let mut rig = Rig::new(&fake);
    assert_eq!(rig.at(0, PLAYING), [refused("no permission")]);
    assert_eq!(rig.shown(), (Refused, None, None, Some(ms(0))));
    assert_eq!(rig.error(), Some("no permission"));
    assert!(fake.calls().is_empty(), "the memory is not asked");

    // Each try opens the card anew (a failed session is let go).
    assert_eq!(fake.script().opened, 1);
    for (until, opened) in [(59, 1), (60, 2), (179, 2), (180, 3), (419, 3), (420, 4)] {
        assert_eq!(rig.run(until, PLAYING), [], "told once");
        assert_eq!(fake.script().opened, opened, "{until} s");
    }
    assert_eq!(rig.state(), Refused);

    // Another reason is news; a card that gives in is held.
    fake.refuse("lock_graphics", failed("the GPU is lost"));
    assert_eq!(rig.run(900, PLAYING), [(900, refused("the GPU is lost"))]);
    fake.allow("lock_graphics");
    assert_eq!(rig.run(1860, PLAYING), [(1860, held())]);
    assert_eq!(rig.error(), None);

    // After that a refusal is news again, and waits a minute again.
    fake.refuse("lock_graphics", failed("the GPU is lost"));
    rig.at(1861, SWITCHED_OFF);
    assert_eq!(rig.at(1862, PLAYING), [refused("the GPU is lost")]);
}

/// A refusal stays shown through a pause, until the clocks are not wanted.
#[test]
fn a_refusal_stays_shown_until_nothing_has_played_for_ten_minutes() {
    let fake = Fake::rtx();
    fake.refuse("lock_graphics", failed("no permission"));
    let mut rig = Rig::new(&fake);
    rig.at(0, PLAYING);
    rig.run(599, QUIET);
    assert_eq!(rig.state(), Refused);
    assert_eq!(rig.error(), Some("no permission"));
    assert_eq!(rig.worker.status().since_ms, Some(ms(0)));
    rig.at(600, QUIET);
    assert_eq!(rig.shown(), (Idle, None, None, Some(ms(600))));
    assert_eq!(rig.error(), None);
    // The next play asks at once, and the same answer is no news.
    fake.calls();
    assert_eq!(rig.at(601, PLAYING), []);
    assert_eq!(rig.state(), Refused);
}

/// A laptop without a memory lock: the graphics clock is held all the same.
#[test]
fn a_card_that_refuses_the_memory_lock_is_held_partly() {
    let fake = Fake::rtx();
    fake.refuse("lock_memory", unsupported("no memory lock"));
    let mut rig = Rig::new(&fake);
    let partly = Event::HeldPartly {
        card: "RTX".to_string(),
        graphics_mhz: 1785,
        why: "no memory lock".to_string(),
    };
    assert_eq!(rig.at(0, PLAYING), [partly]);
    assert_eq!(rig.shown(), (HeldPartly, Some(1785), None, Some(ms(0))));
    assert_eq!(rig.error(), Some("no memory lock"));
    // Told once, asked again after a minute, held meanwhile.
    fake.calls();
    assert_eq!(rig.run(59, PLAYING), []);
    assert!(fake.calls().is_empty());
    assert_eq!(rig.at(60, PLAYING), []);
    assert_eq!(fake.calls(), ["graphics 1785"]);
    assert_eq!(rig.state(), HeldPartly);
    assert_eq!(fake.script().opened, 1, "the session is fine: kept");
    // The memory of a card without that lock has nothing to free.
    fake.refuse("free_memory", unsupported("no memory lock"));
    let freed = Event::Freed {
        why: FreeWhy::SwitchedOff,
        held: Locked {
            graphics: Some(1785),
            memory: None,
        },
    };
    assert_eq!(rig.at(61, SWITCHED_OFF), [freed]);
    assert_eq!(rig.error(), None);
    // The card gives in: both are held, and said so.
    fake.allow("lock_memory");
    assert_eq!(rig.at(62, PLAYING), [held()]);
    assert_eq!(rig.shown(), (Held, Some(1785), Some(9501), Some(ms(62))));
    assert_eq!(rig.error(), None);
}

/// A card that lists no clock is not set to a guessed one.
#[test]
fn a_card_that_lists_no_clock_is_refused() {
    let fake = Fake::rtx();
    fake.script().memory.clear();
    let mut rig = Rig::new(&fake);
    let why = "the card lists no memory clock";
    assert_eq!(rig.at(0, PLAYING), [refused(why)]);
    assert_eq!(rig.state(), Refused);

    let fake = Fake::rtx();
    fake.script().graphics.clear();
    let mut rig = Rig::new(&fake);
    let why = "the card lists no graphics clock";
    assert_eq!(rig.at(0, PLAYING), [refused(why)]);
    assert!(fake.calls().is_empty());
}

/// No NVIDIA: a calm state, told once, looked for again ever less often, and
/// shown before anything plays.
#[test]
fn a_pc_without_nvidia_is_told_once() {
    let fake = Fake::rtx();
    fake.script().absent = Some("no nvml.dll".to_string());
    let mut rig = Rig::new(&fake);
    let told = Event::NoNvidia {
        why: "no nvml.dll".to_string(),
    };
    assert_eq!(rig.at(0, QUIET), [told]);
    assert_eq!(rig.shown(), (NoNvidia, None, None, Some(ms(0))));
    assert_eq!(rig.error(), Some("no nvml.dll"));
    assert_eq!(rig.run(59, PLAYING), []);
    assert_eq!(fake.script().opened, 1);
    assert_eq!(rig.run(179, PLAYING), []);
    assert_eq!(fake.script().opened, 2);
    assert_eq!(rig.run(1500, QUIET), [], "idle for ten minutes: still so");
    assert_eq!(rig.state(), NoNvidia);
    // Switched off: off, with nothing to say.
    assert_eq!(rig.at(1501, SWITCHED_OFF), []);
    assert_eq!(rig.state(), Off);
    assert_eq!(rig.error(), None);
    // A driver that came meanwhile is found at once when it goes on.
    fake.script().absent = None;
    assert_eq!(rig.at(1502, PLAYING), [held()]);
}

/// A driver that does not open its card: refused, and a card that opens
/// lifts it.
#[test]
fn a_card_that_opens_lifts_the_refusal_of_the_opening() {
    let fake = Fake::rtx();
    fake.script().unopenable = Some("nvmlInit_v2: Unknown Error".to_string());
    let mut rig = Rig::new(&fake);
    assert_eq!(rig.at(0, QUIET), [refused("nvmlInit_v2: Unknown Error")]);
    assert_eq!(rig.state(), Refused);
    fake.script().unopenable = None;
    assert_eq!(rig.run(59, QUIET), []);
    assert_eq!(rig.state(), Refused, "looked for again after a minute");
    rig.at(60, QUIET);
    assert_eq!(rig.state(), Idle);
    assert_eq!(rig.error(), None);
}

/// Another program frees the clocks (`nvidia-smi -rgc`): set again after
/// three reads, told once, at most once a minute.
#[test]
fn clocks_freed_by_another_program_are_set_again() {
    let fake = Fake::rtx();
    let mut rig = Rig::new(&fake);
    rig.at(0, PLAYING);
    rig.run(100, PLAYING);
    assert_eq!(fake.script().reads, 10, "every 10 s");
    assert_eq!(rig.running(), (Some(1785), Some(9501)), "as read");
    fake.calls();
    fake.script().graphics_lock = None;
    assert_eq!(rig.run(120, PLAYING), []);
    assert_eq!(rig.state(), Held, "two reads off show nothing yet");
    let moved = Event::Moved {
        set: BOTH,
        read: "1950 / 9501 MHz".to_string(),
    };
    assert_eq!(rig.run(130, PLAYING), [(130, moved)]);
    assert_eq!(fake.calls(), ["graphics 1785", "memory 9501"]);
    // The status shows what the card ran at, not the set clocks, until a
    // read says them again.
    assert_eq!(rig.shown(), (Moved, Some(1785), Some(9501), Some(ms(130))));
    assert_eq!(rig.running(), (Some(1950), Some(9501)));
    let error = rig.error().unwrap_or_default();
    assert!(error.contains("not the held ones"), "{error}");
    rig.run(140, PLAYING);
    assert_eq!(rig.shown(), (Held, Some(1785), Some(9501), Some(ms(140))));
    assert_eq!(rig.error(), None);

    // The memory alone, during a pause: held clocks are watched too. Freed
    // again 70 s after the last set, so the set waits its 2 min (250 s),
    // and the move is no news (not 10 min on the set clocks since).
    rig.run(200, PLAYING);
    fake.calls();
    fake.script().memory_lock = None;
    assert_eq!(rig.run(249, QUIET), []);
    assert!(fake.calls().is_empty(), "not yet: the wait doubled");
    assert_eq!(rig.shown(), (Moved, Some(1785), Some(9501), Some(ms(230))));
    assert_eq!(rig.running(), (Some(1785), Some(9251)));
    assert_eq!(rig.run(260, QUIET), []);
    assert_eq!(fake.calls(), ["graphics 1785", "memory 9501"], "at 250 s");
    assert_eq!(rig.state(), Held);
}

/// The re-applies of `fake`'s card over four hours of play, and the moves
/// and throttles told; `low` says, by second, whether the card runs at
/// 1500 MHz from the next read on.
fn four_hours(fake: &Fake, low: impl Fn(u64) -> bool) -> (usize, Vec<(u64, Event)>) {
    let mut rig = Rig::new(fake);
    assert_eq!(rig.at(0, PLAYING), [held()]);
    fake.calls();
    for secs in 1..=14_400 {
        fake.script().runs_at = low(secs).then_some((1500, 9501));
        rig.at(secs, PLAYING);
    }
    let sets = fake
        .calls()
        .iter()
        .filter(|c| *c == "graphics 1785")
        .count();
    let told = rig
        .events
        .into_iter()
        .filter(|(secs, _)| *secs > 0)
        .collect();
    (sets, told)
}

fn moved(secs: u64) -> (u64, Event) {
    let read = "1500 / 9501 MHz".to_string();
    (secs, Event::Moved { set: BOTH, read })
}

/// A card that keeps its clocks elsewhere for four hours (no reason named):
/// set again 1 min after the lock, then 2, 4 … up to 1 h after each
/// re-apply: 8 times, one WARN (it was 240 times, a WARN each).
#[test]
fn a_card_that_stays_off_the_set_clocks_is_set_again_ever_less_often() {
    let fake = Fake::rtx();
    let (sets, told) = four_hours(&fake, |_| true);
    assert_eq!(sets, 8);
    assert_eq!(told, [moved(60)]);
    let mut rig = Rig::new(&fake);
    rig.at(0, PLAYING);
    rig.run(30, PLAYING);
    assert_eq!(rig.state(), Moved);
    assert_eq!(rig.running(), (Some(1500), Some(9501)));
}

/// A card that hovers (four reads off, two on, over and over) never stands
/// 10 min on the set clocks: told once, its wait grows as if it stayed off.
#[test]
fn a_card_that_hovers_is_told_once_and_set_again_ever_less_often() {
    let fake = Fake::rtx();
    let (sets, told) = four_hours(&fake, |secs| (secs / 10) % 6 < 4);
    assert_eq!(sets, 8);
    assert_eq!(told, [moved(80)]);
}

/// A card that throttles (under the set graphics clock, NVML names a power
/// cap): told once, never set again, shown as `throttled` with the clocks it
/// runs at; once it names no reason it counts as freed.
#[test]
fn a_throttling_card_is_left_alone_and_shown_as_throttled() {
    let fake = Fake::rtx();
    fake.script().reasons = Some(SW_POWER_CAP | 0x1);
    let (sets, told) = four_hours(&fake, |_| true);
    assert_eq!(sets, 0, "a lock that holds is never set again");
    let throttled = Event::Throttled {
        set: BOTH,
        read: "1500 / 9501 MHz".to_string(),
        reasons: "power cap".to_string(),
    };
    assert_eq!(told, [(30, throttled)]);

    let mut rig = Rig::new(&fake);
    rig.at(0, PLAYING);
    fake.script().runs_at = Some((1500, 9501));
    rig.run(20, PLAYING);
    assert_eq!(rig.state(), Held, "two reads show nothing yet");
    rig.run(30, PLAYING);
    assert_eq!(
        rig.shown(),
        (Throttled, Some(1785), Some(9501), Some(ms(30)))
    );
    assert_eq!(rig.running(), (Some(1500), Some(9501)));
    let error = rig.error().unwrap_or_default();
    assert!(
        error.contains("throttles") && error.contains("power cap"),
        "{error}"
    );
    // No reason any more, still low: freed, set again after its minute.
    fake.script().reasons = None;
    fake.calls();
    rig.run(59, PLAYING);
    assert!(fake.calls().is_empty());
    assert_eq!(rig.state(), Moved);
    assert_eq!(rig.run(60, PLAYING), [(60, moved(60).1)]);
    assert_eq!(fake.calls(), ["graphics 1785", "memory 9501"]);
    // Back on the set clocks.
    fake.script().runs_at = None;
    rig.run(70, PLAYING);
    assert_eq!(rig.state(), Held);
    assert_eq!(rig.running(), (Some(1785), Some(9501)));
}

/// A card that only lists its clocks but cannot say the current ones is
/// never judged by them, and asked every 10 s, not at every step.
#[test]
fn a_card_that_cannot_say_its_clocks_is_not_judged() {
    let fake = Fake::rtx();
    fake.refuse("clocks", unsupported("no clock info"));
    let mut rig = Rig::new(&fake);
    rig.at(0, PLAYING);
    fake.calls();
    assert_eq!(rig.run(400, PLAYING), []);
    assert!(fake.calls().is_empty());
    assert_eq!(rig.state(), Held);
    assert_eq!(fake.script().reads, 40, "every 10 s");
    assert_eq!(rig.running(), (None, None));
}

/// A driver reloaded under the hold lost the locks: the session fails, the
/// card is opened anew and the clocks are set again.
#[test]
fn a_session_that_fails_is_opened_anew_and_the_clocks_set_again() {
    let fake = Fake::rtx();
    let mut rig = Rig::new(&fake);
    rig.at(0, PLAYING);
    rig.run(60, PLAYING);
    fake.calls();
    fake.refuse("clocks", failed("the GPU is lost"));
    rig.run(89, PLAYING);
    fake.script().graphics_lock = None;
    let moved = Event::Moved {
        set: BOTH,
        read: "the GPU is lost".to_string(),
    };
    assert_eq!(rig.at(90, PLAYING), [moved]);
    assert_eq!(fake.calls(), ["graphics 1785", "memory 9501"]);
    assert_eq!(fake.script().opened, 4, "each failed read let it go");
    assert_eq!(fake.script().open_now, 1);
}

/// The card disappears under the hold: the state says so.
#[test]
fn a_card_that_disappears_is_no_longer_shown_as_held() {
    let fake = Fake::rtx();
    let mut rig = Rig::new(&fake);
    rig.at(0, PLAYING);
    fake.refuse("clocks", failed("the GPU is lost"));
    rig.at(10, PLAYING);
    fake.script().absent = Some("no NVIDIA card".to_string());
    let gone = Event::NoNvidia {
        why: "no NVIDIA card".to_string(),
    };
    assert_eq!(rig.at(20, PLAYING), [gone]);
    assert_eq!(rig.shown(), (NoNvidia, None, None, Some(ms(20))));
}

/// Clocks that cannot be freed: told once, tried again, both asked each
/// time, and the state never claims they are free.
#[test]
fn clocks_that_cannot_be_freed_are_tried_again() {
    let fake = Fake::rtx();
    let mut rig = Rig::new(&fake);
    rig.at(0, PLAYING);
    fake.calls();
    fake.refuse("free_graphics", failed("no permission"));
    let told = Event::FreeFailed {
        why: "no permission".to_string(),
    };
    assert_eq!(rig.at(600, QUIET), [told]);
    assert_eq!(fake.calls(), ["free memory"], "both are asked");
    assert_eq!(rig.state(), Held);
    assert_eq!(rig.error(), Some("no permission"));
    assert_eq!(rig.run(659, QUIET), []);
    assert!(fake.calls().is_empty());
    assert_eq!(rig.at(660, QUIET), [], "the same answer is no news");
    assert_eq!(fake.calls(), ["free memory"]);
    // The switch off asks at once.
    fake.allow("free_graphics");
    let freed = Event::Freed {
        why: FreeWhy::SwitchedOff,
        held: BOTH,
    };
    assert_eq!(rig.at(661, SWITCHED_OFF), [freed]);
    assert_eq!(rig.shown(), (Off, None, None, Some(ms(661))));
    assert_eq!(rig.error(), None);
}
