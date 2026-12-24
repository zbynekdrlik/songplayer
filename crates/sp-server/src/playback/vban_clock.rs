//! The clocks the VBAN thread and the screen share pace on (#210), and
//! VBAN's policy at a fleet date step (#224 part 2).
//!
//! Both are a [`WallClock`] ticked once per grid boundary passed
//! ([`BoundaryTicker`], the program wall's cadence), so each follows a UTC
//! step at the same time as the program and the source walls — one clock
//! domain. [`WallVbanClock::new`] follows its wall (the screen share: at a date
//! step its boundaries come at most r, under one slot, early).
//! [`WallVbanClock::slewing`] is VBAN's: VBAN has no timecode and its
//! receiver (VB-Matrix at FOH) paces by arrival, so a jump of its clock would
//! send audio at once and a hold would leave a gap. It owes every regrid's
//! movement of the timeline, forward or back, and pays it at
//! [`VBAN_SLEW_PPM`] ([`RemainderSlew`]): every packet interval stays within
//! 4.1667 ms ± 100 ppm. It reads the timeline's LINE
//! ([`WallClock::line_100ns`]), which runs on through a hold, so a residue
//! hold is slewed like a jump.
//!
//! Moved out of `vban_out.rs` (review round 1: that file neared the
//! 1000-line cap); `vban_out` re-exports every item.

use std::time::Duration;

use tracing::warn;

use crate::playback::program_output::BoundaryTicker;
use crate::playback::vban_out::{VBAN_SLEEP_STEP_100NS, VBAN_WAIT_STEPS, VbanClock};
use crate::playback::wallclock::{WallClock, to_us};

/// How fast VBAN's clock pays back a date step's movement (#224 part 2):
/// 40 ppm of its timeline, 100 ns per 2.5 ms, so a whole slot (33.3 ms) is
/// paid in ~14 min. The grid's own packet spacing is 41 666 / 41 667 /
/// 41 668 × 100 ns and each wait rounds to 100 ns, so one interval can pay
/// up to ⌈41 668 × ppm / 10⁶⌉ × 100 ns: at most 2 × 100 ns up to 47 ppm, and
/// every interval stays within 4.1667 ms ± 100 ppm (at 50 ppm a 41 668
/// interval could pay 3 and reach +104 ppm, review round 3). VB-Matrix at
/// FOH runs an ASRC that follows the arrival rate.
pub const VBAN_SLEW_PPM: i64 = 40;

/// The largest line movement VBAN's clock owes (100 ns): one slot (a single
/// epoch's remainder) plus the 3 ms residue
/// ([`STEP_RESIDUE_100NS`](crate::playback::fleet_shift::STEP_RESIDUE_100NS)). A
/// larger one — only a rejoin after the VBAN thread stalled over 10 s, or a
/// wall catching up two epochs at once — is taken at once: slewed at 40 ppm
/// it would keep VBAN's clock off the program for hours (the queue would
/// drop), and VBAN already missed that gap.
pub const VBAN_SLEW_MAX_100NS: i64 = 363_334;

/// VBAN's clock policy at a fleet date step (#224 part 2): SlewRemainder.
///
/// A follow relabels the wall (the whole slots N never reach the timeline)
/// and moves its timeline by the remainder r: a jump ahead, or a hold of a
/// residue of at most ~4 ms. VBAN reads `line − owed`, where `owed` takes
/// that movement at the follow (signed), so VBAN's clock neither jumps nor
/// stops, and then shrinks toward 0 at [`VBAN_SLEW_PPM`] of the elapsed line:
/// every packet goes out on its cadence, r ends up paid over minutes (the
/// queue holds up to r more meanwhile, at most about one block; a hold is
/// sent up to its size early, inside the 2-slot send latency). A movement
/// over [`VBAN_SLEW_MAX_100NS`] is taken at once. Pure: the caller passes
/// the line readings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RemainderSlew {
    /// What was owed at `since_100ns` (100 ns, signed: negative = VBAN's
    /// clock runs ahead of the line, paying a hold back).
    owed_100ns: i64,
    /// The line reading of the last movement.
    since_100ns: i64,
}

impl RemainderSlew {
    /// What is still owed at line reading `t_100ns`: the owed movement,
    /// [`VBAN_SLEW_PPM`] of the line since it closer to 0, never past 0.
    pub fn owed_at(&self, t_100ns: i64) -> i64 {
        let elapsed = (t_100ns - self.since_100ns).max(0);
        let paid = elapsed.saturating_mul(VBAN_SLEW_PPM) / 1_000_000;
        let left = (self.owed_100ns.abs() - paid).max(0);
        self.owed_100ns.signum() * left
    }

    /// The line moved by `jump_100ns` (signed), reading `t_100ns` after the
    /// movement: owe it on top of what is still owed, so the clock reads the
    /// same instant as right before it. Over [`VBAN_SLEW_MAX_100NS`] it is
    /// not owed (the clock takes it at once): returns whether it was owed.
    pub fn owe(&mut self, jump_100ns: i64, t_100ns: i64) -> bool {
        if jump_100ns.abs() > VBAN_SLEW_MAX_100NS {
            self.since_100ns += jump_100ns;
            return false;
        }
        let before = self.owed_at(t_100ns - jump_100ns);
        self.owed_100ns = before + jump_100ns;
        self.since_100ns = t_100ns;
        true
    }

    /// VBAN's clock at line reading `t_100ns`.
    pub fn clock_100ns(&self, t_100ns: i64) -> i64 {
        t_100ns - self.owed_at(t_100ns)
    }
}

/// Production clock (module doc): a [`WallClock`] ticked once per grid
/// boundary passed. [`new`](Self::new) follows the wall (the screen share);
/// [`slewing`](Self::slewing) is VBAN's ([`RemainderSlew`]).
pub struct WallVbanClock {
    wall: WallClock,
    ticker: BoundaryTicker,
    /// `Some` = SlewRemainder (VBAN).
    slew: Option<RemainderSlew>,
    /// The wall's summed line movement already owed
    /// (`WallShift::moved_100ns`).
    moved_seen: i64,
    /// Movements over [`VBAN_SLEW_MAX_100NS`] taken at once so far.
    taken_at_once: u64,
}

impl WallVbanClock {
    pub fn new(wall: WallClock) -> Self {
        Self {
            moved_seen: wall.shift().moved_100ns,
            wall,
            ticker: BoundaryTicker::default(),
            slew: None,
            taken_at_once: 0,
        }
    }

    /// Movements over [`VBAN_SLEW_MAX_100NS`] this clock took at once instead
    /// of owing them. Test-facing: in production each one shows as its WARN
    /// (`vban clock: the timeline moved more than a slot at once`).
    pub fn taken_at_once(&self) -> u64 {
        self.taken_at_once
    }

    /// VBAN's clock: `wall`'s timeline line minus the date-step movement it
    /// still owes ([`RemainderSlew`], #224 part 2).
    pub fn slewing(wall: WallClock) -> Self {
        Self {
            slew: Some(RemainderSlew::default()),
            ..Self::new(wall)
        }
    }

    /// After a wall tick: its regrids / rejoins moved the timeline — owe the
    /// movement since the last look, or take it at once when it is over
    /// [`VBAN_SLEW_MAX_100NS`] (one WARN).
    fn owe_regrid(&mut self) {
        let shift = self.wall.shift();
        if shift.moved_100ns == self.moved_seen {
            return;
        }
        let jump = shift.moved_100ns - self.moved_seen;
        self.moved_seen = shift.moved_100ns;
        let line = self.wall.line_100ns();
        if let Some(slew) = self.slew.as_mut()
            && !slew.owe(jump, line)
        {
            self.taken_at_once += 1;
            warn!(
                jump_us = to_us(jump),
                "vban clock: the timeline moved more than a slot at once (a rejoin after a stall, or two date steps) — taken at once, not slewed (#224)"
            );
        }
    }
}

impl VbanClock for WallVbanClock {
    fn now_100ns(&mut self) -> i64 {
        let now = self.wall.now_100ns();
        for _ in 0..self.ticker.advance(now) {
            self.wall.tick();
            self.owe_regrid();
        }
        match self.slew {
            Some(slew) => slew.clock_100ns(self.wall.line_100ns()),
            None => self.wall.now_100ns(),
        }
    }

    fn sleep_100ns(&mut self, d_100ns: i64) {
        std::thread::sleep(Duration::from_nanos(d_100ns.max(0) as u64 * 100));
    }

    fn slew_owed_100ns(&self) -> i64 {
        self.slew
            .map_or(0, |slew| slew.owed_at(self.wall.line_100ns()))
    }

    fn moved_100ns(&self) -> i64 {
        self.wall.shift().moved_100ns
    }

    /// The wall's relabel registry labels the reading (#210 part 2: the
    /// UTC instant of a late packet).
    fn label_100ns(&self, t_100ns: i64) -> i64 {
        self.wall.fleet().label_100ns(t_100ns)
    }
}
/// #233: sleep from `now_100ns` until `end_100ns` in sleeps of at most
/// [`VBAN_SLEEP_STEP_100NS`] (under the wall's tick cap per read), reading the clock
/// between two of them (each read ticks the wall) and planning the next from
/// that read, so an oversleep never adds up. The read after the last sleep is
/// the caller's.
pub fn sleep_until(clock: &mut dyn VbanClock, now_100ns: i64, end_100ns: i64) {
    let mut now = now_100ns;
    for _ in 0..VBAN_WAIT_STEPS {
        let left = end_100ns - now;
        if left <= 0 {
            return;
        }
        let step = left.min(VBAN_SLEEP_STEP_100NS);
        clock.sleep_100ns(step);
        if step == left {
            return;
        }
        now = clock.now_100ns();
    }
}
