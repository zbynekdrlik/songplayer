//! One take: received frames in, one axis out.
//!
//! **Placement.** A stamp names a slot of the 30 fps grid
//! (`sp_core::genlock`). The axis starts [`LEAD_SLOTS`] after the first slot
//! that both sides have reached. A picture stands at its slot; a sound block
//! starts at its slot's sample, 1600 a slot. Nothing uses the arrival time or
//! the arrival order, so a buffer between the sender and here cannot move
//! sound against picture.
//!
//! **Counting.** Every slot must hold one picture and exactly 1600 samples.
//! A hole stays a hole (no picture; silence) and is counted; so is a doubled
//! slot (its first content stays), a stamp off the grid, and a stamp that
//! goes back. One sound slot may come in several blocks of one stamp: they
//! follow each other.

use sp_core::genlock::audio::samples_per_boundary;
use sp_core::genlock::{
    GENLOCK_GRID_FPS, floor_boundary_100ns, grid_boundary_100ns, grid_index_100ns,
};

use crate::report::{Arrival, Fault, FaultKind, Side, SideReport};

/// The one sample rate `SP-program` sends.
pub const SAMPLE_RATE: i32 = 48_000;
/// Slots thrown away after both sides flow: a fresh connection's first frames
/// may be incomplete.
pub const LEAD_SLOTS: i64 = 30;
/// Stamps are UTC since the Unix epoch, 100 ns: the years 2020 to 2100, the
/// range a genlock receiver accepts (`genlock.rs`). NDI's own "no stamp"
/// (`i64::MAX`) lies outside.
const FLEET_STAMPS: std::ops::Range<i64> = 15_778_368_000_000_000..41_024_448_000_000_000;

/// One received frame.
struct Frame<T> {
    /// Grid slot of the stamp.
    slot: i64,
    /// The stamp is that slot's own.
    on_grid: bool,
    /// Arrival minus stamp, 100 ns.
    late_100ns: i64,
    data: T,
}

impl<T> Frame<T> {
    fn new(stamp: i64, arrived: i64, data: T) -> Result<Self, String> {
        if !FLEET_STAMPS.contains(&stamp) {
            return Err(format!("the stamp {stamp} is no fleet time"));
        }
        let boundary = floor_boundary_100ns(stamp, GENLOCK_GRID_FPS);
        Ok(Self {
            slot: grid_index_100ns(boundary, GENLOCK_GRID_FPS),
            on_grid: boundary == stamp,
            late_100ns: arrived - stamp,
            data,
        })
    }
}

/// The frames of a take as they came.
pub struct Take {
    slots: i64,
    pictures: Vec<Frame<Vec<u8>>>,
    /// Interleaved.
    sound: Vec<Frame<Vec<f32>>>,
    channels: Option<usize>,
}

/// A take on its axis.
#[derive(Debug, PartialEq)]
pub struct Placed {
    /// The stamp the axis starts at, 100 ns.
    pub start_100ns: i64,
    /// One entry a slot, `None` = no picture came for it.
    pub pictures: Vec<Option<Vec<u8>>>,
    /// Interleaved, `slots · samples_per_slot · channels`; silence where none came.
    pub sound: Vec<f32>,
    pub channels: usize,
    pub picture_report: SideReport,
    pub sound_report: SideReport,
    /// Every fault, in time order per side, the pictures first.
    pub faults: Vec<Fault>,
}

/// Samples of one slot.
pub fn samples_per_slot() -> usize {
    samples_per_boundary(i64::from(SAMPLE_RATE), GENLOCK_GRID_FPS)
}

/// The time of slot `n` of an axis starting at slot `first`, 100 ns.
pub fn slot_time_100ns(first: i64, n: usize) -> i64 {
    grid_boundary_100ns(first + n as i64, GENLOCK_GRID_FPS)
        - grid_boundary_100ns(first, GENLOCK_GRID_FPS)
}

impl Take {
    /// A take of `seconds`.
    pub fn new(seconds: u32) -> Self {
        Self {
            slots: i64::from(seconds) * GENLOCK_GRID_FPS,
            pictures: Vec::new(),
            sound: Vec::new(),
            channels: None,
        }
    }

    /// A downscaled picture stamped `stamp` that came at `arrived` (UTC, 100 ns).
    pub fn picture(&mut self, stamp: i64, arrived: i64, small: Vec<u8>) -> Result<(), String> {
        let frame = Frame::new(stamp, arrived, small).map_err(|e| format!("picture: {e}"))?;
        self.pictures.push(frame);
        Ok(())
    }

    /// A sound block, one slice per channel.
    pub fn sound(
        &mut self,
        stamp: i64,
        arrived: i64,
        rate: i32,
        planes: &[&[f32]],
    ) -> Result<(), String> {
        if rate != SAMPLE_RATE {
            return Err(format!("sound: {rate} Hz, not {SAMPLE_RATE}"));
        }
        let Some(first) = planes.first() else {
            return Err("sound: a block with no channel".into());
        };
        let channels = *self.channels.get_or_insert(planes.len());
        if channels != planes.len() {
            return Err(format!("sound: {} channels after {channels}", planes.len()));
        }
        let interleaved = (0..first.len())
            .flat_map(|i| planes.iter().map(move |plane| plane[i]))
            .collect();
        let frame = Frame::new(stamp, arrived, interleaved).map_err(|e| format!("sound: {e}"))?;
        self.sound.push(frame);
        Ok(())
    }

    /// Whether a picture / a sound block has come yet.
    pub fn seen(&self) -> (bool, bool) {
        (!self.pictures.is_empty(), !self.sound.is_empty())
    }

    /// The axis' first slot, once both sides flow.
    fn first_slot(&self) -> Option<i64> {
        let picture = self.pictures.first()?.slot;
        let sound = self.sound.first()?.slot;
        Some(picture.max(sound) + LEAD_SLOTS)
    }

    /// Both sides have brought a frame past the axis' end.
    pub fn complete(&self) -> bool {
        let Some(end) = self.first_slot().map(|first| first + self.slots) else {
            return false;
        };
        self.pictures.iter().rev().any(|f| f.slot >= end)
            && self.sound.iter().rev().any(|f| f.slot >= end)
    }

    /// Place everything that came. `Err` names the side that never flowed.
    pub fn place(self) -> Result<Placed, String> {
        let first = self.first_slot().ok_or(match self.seen() {
            (false, _) => "no picture came",
            (true, _) => "no sound came",
        })?;
        let channels = self.channels.unwrap_or(0);
        let slots = self.slots as usize;
        let mut faults = Vec::new();

        let mut pictures: Vec<Option<Vec<u8>>> = vec![None; slots];
        let mut side = Counting::new(Side::Picture, first);
        for (n, small) in side.inside(self.pictures, slots) {
            if pictures[n].is_some() {
                side.fault(n, FaultKind::Doubled);
            } else {
                pictures[n] = Some(small);
            }
        }
        for (n, picture) in pictures.iter().enumerate() {
            // RED: a hole is not counted.
            if picture.is_none() && n == slots {
                side.fault(n, FaultKind::Missing);
            }
        }
        let picture_report = side.finish(&mut faults);

        let mut blocks: Vec<Vec<f32>> = vec![Vec::new(); slots];
        let mut side = Counting::new(Side::Sound, first);
        for (n, samples) in side.inside(self.sound, slots) {
            blocks[n].extend(samples);
        }
        let whole = samples_per_slot() * channels;
        let mut sound = Vec::with_capacity(slots * whole);
        for (n, block) in blocks.iter_mut().enumerate() {
            if block.is_empty() {
                side.fault(n, FaultKind::Missing);
            } else if block.len() < whole {
                side.fault(n, FaultKind::Short);
            } else if block.len() > whole {
                side.fault(n, FaultKind::Doubled);
            }
            block.resize(whole, 0.0);
            sound.append(block);
        }
        let sound_report = side.finish(&mut faults);

        Ok(Placed {
            start_100ns: grid_boundary_100ns(first, GENLOCK_GRID_FPS),
            pictures,
            sound,
            channels,
            picture_report,
            sound_report,
            faults,
        })
    }
}

/// One side's counts while it is placed.
struct Counting {
    side: Side,
    first: i64,
    frames: u64,
    arrival: Option<Arrival>,
    faults: Vec<(usize, FaultKind)>,
}

impl Counting {
    fn new(side: Side, first: i64) -> Self {
        Self {
            side,
            first,
            frames: 0,
            arrival: None,
            faults: Vec::new(),
        }
    }

    /// The frames on the axis with their slot on it, in arrival order; the
    /// faults of a stamp itself are counted here.
    fn inside<T>(&mut self, frames: Vec<Frame<T>>, slots: usize) -> Vec<(usize, T)> {
        let mut newest = 0;
        let mut out = Vec::new();
        for frame in frames {
            let Some(n) = usize::try_from(frame.slot - self.first)
                .ok()
                .filter(|&n| n < slots)
            else {
                continue;
            };
            self.frames += 1;
            self.arrival = Some(Arrival::with(self.arrival, frame.late_100ns));
            if !frame.on_grid {
                self.fault(n, FaultKind::OffGrid);
            }
            if n < newest {
                self.fault(n, FaultKind::OutOfOrder);
            }
            newest = newest.max(n);
            // RED: placed in the order of arrival.
            out.push((out.len().min(slots - 1), frame.data));
        }
        out
    }

    fn fault(&mut self, n: usize, kind: FaultKind) {
        self.faults.push((n, kind));
    }

    /// The side's report; its faults go to `all` in time order.
    fn finish(mut self, all: &mut Vec<Fault>) -> SideReport {
        self.faults.sort_by_key(|&(n, _)| n);
        let count = |kind| self.faults.iter().filter(|f| f.1 == kind).count() as u64;
        let report = SideReport {
            frames: self.frames,
            missing: count(FaultKind::Missing),
            short: count(FaultKind::Short),
            doubled: count(FaultKind::Doubled),
            out_of_order: count(FaultKind::OutOfOrder),
            off_grid: count(FaultKind::OffGrid),
            arrival: self.arrival,
        };
        all.extend(self.faults.iter().map(|&(n, kind)| Fault {
            t_s: slot_time_100ns(self.first, n) as f64 / 1e7,
            side: self.side,
            kind,
        }));
        report
    }
}

#[cfg(test)]
#[path = "take_tests.rs"]
mod tests;
