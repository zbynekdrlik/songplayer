//! #289 step 4: when a VBAN output's packets go out and what stands in for a
//! boundary that never came, a child module of `vban_out.rs` (its 1000-line
//! cap).
//!
//! **When.** The entry's `delay_ms` counts from a block's stamp to its first
//! sample leaving the PC. The rate converter's delay and the 5 ms the splice
//! holds back for a fade out lie between the two, so the first packet goes
//! out that much earlier ([`Timing::first_100ns`]): neither adds any delay.
//! The least delay is [`LEAD_100NS`] + the converter's.
//!
//! **A hole.** Packets carry no time and the receiver plays what arrives, so
//! two blocks that do not follow each other would be joined with a click it
//! cannot see. [`Stamps`] compares each stamp with the last one: a jump that
//! VBAN's own clock did not make (a date step moves both) is a gap. The end
//! of the old audio fades out, the start of the new one fades in, the hole is
//! counted, and a missing boundary whose packets are not due yet goes out as
//! silence in its own place, so the receiver never runs short.
//!
//! **Sound and silence.** The program's standby silence (and a block that was
//! none) comes on the next stamp: no hole, but a step of the sound, so it goes
//! under the same fades, both ways ([`Fades::coming`]). An output that stops
//! sends one faded tail ([`VbanSender::finish`]).

use crate::playback::asio_out::ms_to_100ns;
use crate::playback::asrc::Splice;
use crate::playback::asrc_servo::{HOLD_100NS, SLOT_100NS, frames_to_100ns};
use crate::playback::vban_packet::VBAN_CHANNELS;
use crate::playback::vban_rate::{block_frames_at, conversion_delay_frames};

use super::{VBAN_LATE_100NS, VbanClock, VbanOut, VbanSender, VbanSink};

/// The least delay before the converter's own: what the low-latency switch
/// had (15 ms; #289: the hand-off's lateness is under 10 ms in steady state).
pub const LEAD_100NS: i64 = 150_000;
/// A due time further ahead than the delay and this is a clock mismatch: six
/// slots.
const WAIT_BEYOND_DELAY_100NS: i64 = 6 * SLOT_100NS;
/// How long after VBAN's clock took a date step the stamp that jumps with it
/// may come, over the output's own delay: 1 s.
const MOVED_FOR_100NS: i64 = 10_000_000;

/// When an output's packets go out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// The delay it plays at, from the stamp: the entry's, or the least one.
    pub delay_100ns: i64,
    pub least_100ns: i64,
    /// From a block's stamp to its first packet.
    pub first_100ns: i64,
    /// The longest wait for a packet.
    pub max_wait_100ns: i64,
}

impl Timing {
    /// Of an output at `rate_hz` whose entry asks for `delay_ms`.
    pub fn of(delay_ms: f64, rate_hz: u32) -> Self {
        let rate = f64::from(rate_hz);
        let convert = frames_to_100ns(conversion_delay_frames(rate_hz) as i64, rate);
        let least_100ns = LEAD_100NS + convert;
        let delay_100ns = ms_to_100ns(delay_ms).max(least_100ns);
        Self {
            delay_100ns,
            least_100ns,
            first_100ns: delay_100ns - convert - HOLD_100NS,
            max_wait_100ns: delay_100ns + WAIT_BEYOND_DELAY_100NS,
        }
    }
}

/// How a block's stamp follows the last one's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follow {
    /// Nothing was sent before it.
    First,
    /// The next boundary.
    Next,
    /// This many boundaries are missing before it (at least one).
    Gap(i64),
    /// The program's timeline went back, or by less than a slot.
    Jump,
}

/// The stamps of the blocks sent, against VBAN's own clock.
#[derive(Debug, Default)]
pub struct Stamps {
    last_due: Option<i64>,
    /// VBAN's clock's summed movements as last seen.
    moved_seen: Option<i64>,
    /// A movement no stamp has shown yet, and when it was seen.
    moved: i64,
    moved_at: i64,
}

impl Stamps {
    /// The block of `due_100ns`, taken at `now_100ns` by an output playing
    /// `delay_100ns` behind; `moved_100ns` = `VbanClock::moved_100ns`.
    pub fn see(
        &mut self,
        due_100ns: i64,
        now_100ns: i64,
        moved_100ns: i64,
        delay_100ns: i64,
    ) -> Follow {
        if now_100ns - self.moved_at > MOVED_FOR_100NS + delay_100ns {
            self.moved = 0;
        }
        let by = moved_100ns - self.moved_seen.replace(moved_100ns).unwrap_or(moved_100ns);
        if by != 0 {
            self.moved += by;
            self.moved_at = now_100ns;
        }
        let Some(last) = self.last_due.replace(due_100ns) else {
            return Follow::First;
        };
        let off = due_100ns - last - SLOT_100NS;
        if off.abs() < SLOT_100NS / 2 {
            return Follow::Next;
        }
        let off = off - std::mem::take(&mut self.moved);
        if off.abs() < SLOT_100NS / 2 {
            return Follow::Next;
        }
        match (off + SLOT_100NS / 2).div_euclid(SLOT_100NS) {
            missing if missing > 0 => Follow::Gap(missing),
            _ => Follow::Jump,
        }
    }

    /// Nothing is sent any more: the next block is a first one. Whether
    /// anything was.
    pub fn forget(&mut self) -> bool {
        self.last_due.take().is_some()
    }
}

/// The missing boundaries before `due_100ns` whose first packet can still go
/// out in time, oldest first.
pub fn fills(
    timing: Timing,
    due_100ns: i64,
    missing: i64,
    now_100ns: i64,
) -> impl Iterator<Item = i64> {
    // What the delay holds back; a longer hole is past due.
    let held = timing.max_wait_100ns / SLOT_100NS;
    (1..=missing.min(held))
        .rev()
        .map(move |back| due_100ns - back * SLOT_100NS)
        .filter(move |due| due + timing.first_100ns >= now_100ns - VBAN_LATE_100NS)
}

/// The fades of one output, at its rate.
pub struct Fades {
    rate_hz: u32,
    /// The last boundary was silence (`None` before the first).
    silent: Option<bool>,
    splice: Splice,
    zeros: Vec<f32>,
}

impl Fades {
    pub fn new(rate_hz: u32) -> Self {
        let block = block_frames_at(rate_hz);
        Self {
            rate_hz,
            silent: None,
            splice: Splice::new(f64::from(rate_hz), 0, block),
            zeros: vec![0.0; block * VBAN_CHANNELS],
        }
    }

    /// Nothing is sent any more: the held end of the old audio is forgotten.
    pub fn forget(&mut self) {
        *self = Self::new(self.rate_hz);
    }

    /// The coming block does not follow the last one: `mixed_frames` at its
    /// start hold something of both ([`VbanRateConverter::change_frames`]).
    ///
    /// [`VbanRateConverter::change_frames`]: crate::playback::vban_rate::VbanRateConverter::change_frames
    pub fn change(&mut self, mixed_frames: usize) {
        self.splice.mute_change(mixed_frames.max(1));
    }

    /// The coming block is silence, or sound: one after the other steps the
    /// sound even on consecutive stamps, so it is a change like a jump.
    pub fn coming(&mut self, silent: bool, mixed_frames: usize) {
        if self.silent.replace(silent).is_some_and(|was| was != silent) {
            self.change(mixed_frames);
        }
    }

    /// One converted block (`None` = silence) as it is sent, the splice's
    /// hold later.
    pub fn block(&mut self, converted: Option<&[f32]>) -> &[f32] {
        let block = converted
            .filter(|b| b.len() == self.zeros.len())
            .unwrap_or(&self.zeros);
        self.splice.process(block)
    }
}

impl VbanSender {
    /// The output stops: what it still holds back fades out in the first
    /// packets of the next boundary, on their schedule, and no more of it goes
    /// out: under 10 ms. An output built in its place knows nothing of it.
    /// Normally that one's first packet comes later; it overlaps the tail, as
    /// it may the last block, when the new delay is much shorter and the
    /// source hands its blocks over at their boundary, not a slot ahead (the
    /// screen share, 66.667 -> 20 ms). Nothing when nothing was sent, or when the
    /// receiver ran dry already.
    pub(super) fn finish(
        &mut self,
        out: &VbanOut,
        sink: &mut dyn VbanSink,
        clock: &mut dyn VbanClock,
    ) {
        let cfg = out.config();
        let Some(last) = self.stamps.last_due.filter(|_| cfg.is_active()) else {
            return;
        };
        let after = last + 2 * SLOT_100NS;
        if let Some(due) = fills(self.timing, after, 1, clock.now_100ns()).next() {
            self.fades.change(self.converter.change_frames());
            self.encode(&cfg, None);
            let packets = self
                .fades
                .splice
                .held_frames()
                .div_ceil(self.format.packet_frames());
            self.send_packets(out, &cfg, due, packets, sink, clock);
            let unsent = self.format.packets_per_block() - packets;
            self.encoder.take_back(unsent);
        }
        self.stamps.forget();
    }
}

#[cfg(test)]
#[path = "vban_timing_tests.rs"]
mod tests;
