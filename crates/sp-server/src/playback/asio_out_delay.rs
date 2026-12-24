//! #289 step 4: when an ASIO / Dante output plays, a child module of
//! `asio_out.rs` (its 1000-line cap).
//!
//! An entry's `delay_ms` counts from a block's stamp to its sound leaving the
//! device, so the drift servo (which holds the time until the ring's reader)
//! aims at that less what comes after the ring: the resampler and the
//! device's own latency ([`beyond_100ns`]). A device that says its latency
//! changed moves the servo's target, not the sound.
//!
//! An entry from before step 4 (`hand_off_delay`) aims at two slots + its
//! delay, as it always did, whatever the device adds. Only an open device
//! tells how much that is, so the output itself finds out: once the servo has
//! measured a window, the same instant is known from the stamp
//! ([`OutputDelay::settled`]), the output takes it over in place (the servo's
//! target does not move) and reports it (`AsioStatus::stamp_delay_ms`);
//! `audio_out_seed.rs` then writes it to the stored entry.

use serde::{Deserialize, Serialize};
use sp_core::audio_outputs::OutputEntry;

use super::{AsioOut, Run};
use crate::playback::asio_state::CONCEAL_GUARD_100NS;
use crate::playback::asrc_servo::{BASE_LATENCY_100NS, HOLD_100NS, frames_to_100ns};
use crate::playback::audio_out_queue::lock;

/// How late a block may be handed over at the least delay: a block made at
/// its boundary (the screen share's, a fill's) and the worker's wake.
pub const HAND_OFF_100NS: i64 = 100_000;

/// What an output's delay counts from.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputDelay {
    /// Added to the two slots until the ring's reader, ms (before step 4).
    HandOff(f64),
    /// From the stamp to the sound leaving the device, ms.
    Stamp(f64),
}

/// `ms` in 100 ns.
pub fn ms_to_100ns(ms: f64) -> i64 {
    (ms * 10_000.0).round() as i64
}

/// `v` in ms.
pub fn ms_of(v_100ns: i64) -> f64 {
    v_100ns as f64 / 10_000.0
}

/// `ms` to the stored grain, a thousandth.
pub fn round_ms(ms: f64) -> f64 {
    (ms * 1_000.0).round() / 1_000.0
}

/// What a sample still needs once it left the ring's writer side, 100 ns: the
/// resampler's delay and the device's latency.
pub fn beyond_100ns(asrc_frames: usize, device_frames: u32, rate: f64) -> i64 {
    frames_to_100ns(asrc_frames as i64 + i64::from(device_frames), rate)
}

/// The least time the servo can hold for a device calling back every
/// `buffer_frames`: the splice's hold, one callback, the silence's guard
/// (`asio_state::conceal_frames`) and the hand-off. Never over the two slots
/// every output had before.
pub fn min_target_100ns(buffer_frames: u32, rate: f64) -> i64 {
    let callback = frames_to_100ns(i64::from(buffer_frames), rate);
    (HOLD_100NS + callback + CONCEAL_GUARD_100NS + HAND_OFF_100NS).min(BASE_LATENCY_100NS)
}

impl OutputDelay {
    /// The entry's.
    pub fn of(entry: &OutputEntry) -> Self {
        if entry.hand_off_delay {
            Self::HandOff(entry.delay_ms)
        } else {
            Self::Stamp(entry.delay_ms)
        }
    }

    /// The most the servo can be asked to hold, 100 ns (the ring's size, known
    /// before the device's latency is).
    pub fn most_100ns(self) -> i64 {
        match self {
            Self::HandOff(ms) => BASE_LATENCY_100NS + ms_to_100ns(ms),
            Self::Stamp(ms) => ms_to_100ns(ms).max(BASE_LATENCY_100NS),
        }
    }

    /// The servo's target with `beyond_100ns` behind the ring, never under
    /// `min_100ns`.
    pub fn target_100ns(self, beyond_100ns: i64, min_100ns: i64) -> i64 {
        match self {
            Self::HandOff(_) => self.most_100ns(),
            Self::Stamp(ms) => (ms_to_100ns(ms) - beyond_100ns).max(min_100ns),
        }
    }

    /// The same instant counted from the stamp.
    pub fn settled(self, beyond_100ns: i64) -> Self {
        match self {
            Self::HandOff(_) => Self::Stamp(round_ms(ms_of(self.most_100ns() + beyond_100ns))),
            Self::Stamp(_) => self,
        }
    }

    /// The delay from the stamp, ms; `None` while it counts the old way.
    pub fn stamp_ms(self) -> Option<f64> {
        match self {
            Self::HandOff(_) => None,
            Self::Stamp(ms) => Some(ms),
        }
    }
}

impl AsioOut {
    /// What its delay counts from now.
    pub fn delay(&self) -> OutputDelay {
        *lock(&self.delay)
    }

    /// The same instant, counted from the stamp now.
    pub(super) fn settle(&self, delay: OutputDelay) {
        *lock(&self.delay) = delay;
    }

    /// The device's latency its delay was settled with in this process, ms
    /// (#289 review M6: an open logs it beside the latency it finds).
    pub(super) fn settled_with_ms(&self) -> Option<f64> {
        *lock(&self.settled_with_ms)
    }
}

impl Run {
    /// What this run's device and resampler add behind the ring, 100 ns.
    pub(super) fn beyond_100ns(&self) -> i64 {
        beyond_100ns(
            self.asrc.delay_frames(),
            self.driver_latency_frames,
            self.opened.rate,
        )
    }

    /// The device's own latency, ms, to a thousandth.
    pub(super) fn device_ms(&self) -> f64 {
        round_ms(f64::from(self.driver_latency_frames) * 1_000.0 / self.opened.rate)
    }

    fn min_target_100ns(&self) -> i64 {
        min_target_100ns(self.opened.buffer_frames, self.opened.rate)
    }

    /// The servo's target for `out` on this device.
    pub(super) fn target_100ns(&self, out: &AsioOut) -> i64 {
        out.delay()
            .target_100ns(self.beyond_100ns(), self.min_target_100ns())
    }

    /// The least `delay_ms` this device can play, ms.
    pub(super) fn min_delay_ms(&self) -> f64 {
        round_ms(ms_of(self.min_target_100ns() + self.beyond_100ns()))
    }

    /// Once the servo measured a window: an old entry's delay is known from
    /// the stamp, and the output counts from there on.
    pub(super) fn settle(&self, out: &AsioOut) {
        let delay = out.delay();
        if delay.stamp_ms().is_some() || self.servo.status().latency_ms == 0.0 {
            return;
        }
        let settled = delay.settled(self.beyond_100ns());
        out.settle(settled);
        *lock(&out.settled_with_ms) = Some(self.device_ms());
        tracing::info!(
            id = %out.id,
            before = ?delay,
            now = ?settled,
            device_latency_ms = self.device_ms(),
            "asio output: the delay counts from the stamp now (the same instant)"
        );
    }
}

#[cfg(test)]
#[path = "asio_out_tests_delay.rs"]
mod tests;
