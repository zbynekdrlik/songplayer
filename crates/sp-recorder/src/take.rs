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
//! goes back. A step of the fleet clock makes such faults in both sides at
//! once (`clock`): it is named, and [`Left`] says what it does not explain.
//! One sound slot may come in several blocks of one stamp: they
//! follow each other.

use sp_core::genlock::audio::samples_per_boundary;
use sp_core::genlock::{
    GENLOCK_GRID_FPS, floor_boundary_100ns, grid_boundary_100ns, grid_index_100ns,
};

use crate::clock::{self, Arrived, Found};
use crate::report::{Arrival, ClockStep, Fault, FaultKind, Left, Side, SideReport};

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

/// A frame as the counting sees it.
#[derive(Clone, Copy)]
struct Seen {
    slot: i64,
    on_grid: bool,
    /// Of what a slot holds: a picture, or samples.
    amount: usize,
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

    fn arrived(&self) -> Arrived {
        Arrived {
            slot: self.slot,
            late_100ns: self.late_100ns,
        }
    }

    fn seen(&self, amount: usize) -> Seen {
        Seen {
            slot: self.slot,
            on_grid: self.on_grid,
            amount,
        }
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
    pub clock_steps: Vec<ClockStep>,
    /// The faults no clock step explains.
    pub left: Left,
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

    /// A downscaled picture stamped `stamp` that came at `arrived` (100 ns,
    /// UTC on a clock that does not step during the take).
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
        let whole = samples_per_slot() * channels;
        let on_axis = |slot: i64| usize::try_from(slot - first).ok().filter(|&n| n < slots);

        let seen_pictures: Vec<Seen> = self.pictures.iter().map(|f| f.seen(1)).collect();
        let seen_sound: Vec<Seen> = self.sound.iter().map(|f| f.seen(f.data.len())).collect();
        let picture_faults = faults(&seen_pictures, first, slots, 1);
        let sound_faults = faults(&seen_sound, first, slots, whole);
        let picture_report = report(&self.pictures, on_axis, &picture_faults);
        let sound_report = report(&self.sound, on_axis, &sound_faults);
        let at = |side| {
            move |&(n, kind): &(usize, FaultKind)| Fault {
                t_s: slot_time_100ns(first, n) as f64 / 1e7,
                side,
                kind,
            }
        };
        let all = (picture_faults.iter().map(at(Side::Picture)))
            .chain(sound_faults.iter().map(at(Side::Sound)))
            .collect();

        let arrived_pictures: Vec<Arrived> = self.pictures.iter().map(Frame::arrived).collect();
        let arrived_sound: Vec<Arrived> = self.sound.iter().map(Frame::arrived).collect();
        let steps = clock::steps(&arrived_pictures, &arrived_sound);
        let left = if steps.is_empty() {
            Left::of(&picture_faults, &sound_faults)
        } else {
            let pictures = relabelled(&seen_pictures, &steps, |step| step.picture_at);
            let sound = relabelled(&seen_sound, &steps, |step| step.sound_at);
            let slots = common_slots(&pictures, &sound, first, slots);
            Left::of(
                &faults(&pictures, first, slots, 1),
                &faults(&sound, first, slots, whole),
            )
        };

        let mut pictures: Vec<Option<Vec<u8>>> = vec![None; slots];
        for frame in self.pictures {
            if let Some(n) = on_axis(frame.slot) {
                pictures[n].get_or_insert(frame.data);
            }
        }
        let mut blocks: Vec<Vec<f32>> = vec![Vec::new(); slots];
        for frame in self.sound {
            if let Some(n) = on_axis(frame.slot) {
                blocks[n].extend(frame.data);
            }
        }
        let mut sound = Vec::with_capacity(slots * whole);
        for block in &mut blocks {
            block.resize(whole, 0.0);
            sound.append(block);
        }

        Ok(Placed {
            start_100ns: grid_boundary_100ns(first, GENLOCK_GRID_FPS),
            pictures,
            sound,
            channels,
            picture_report,
            sound_report,
            faults: all,
            clock_steps: steps.iter().map(|step| step.on_axis(first)).collect(),
            left,
        })
    }
}

/// One side's faults on an axis of `slots` from slot `first`, in time order.
/// A slot is whole with `whole` of what its frames carry.
fn faults(side: &[Seen], first: i64, slots: usize, whole: usize) -> Vec<(usize, FaultKind)> {
    let mut held = vec![0; slots];
    let mut newest = 0;
    let mut out = Vec::new();
    for frame in side {
        let Some(n) = usize::try_from(frame.slot - first)
            .ok()
            .filter(|&n| n < slots)
        else {
            continue;
        };
        if !frame.on_grid {
            out.push((n, FaultKind::OffGrid));
        }
        if n < newest {
            out.push((n, FaultKind::OutOfOrder));
        }
        newest = newest.max(n);
        held[n] += frame.amount;
    }
    for (n, held) in held.into_iter().enumerate() {
        if held == 0 {
            out.push((n, FaultKind::Missing));
        } else if held < whole {
            out.push((n, FaultKind::Short));
        } else if held > whole {
            out.push((n, FaultKind::Doubled));
        }
    }
    out.sort_by_key(|&(n, _)| n);
    out
}

/// `side` with every clock step taken back: the slots its frames would carry
/// on a clock that never stepped.
fn relabelled(side: &[Seen], steps: &[Found], at: impl Fn(&Found) -> usize) -> Vec<Seen> {
    side.iter()
        .enumerate()
        .map(|(i, &frame)| {
            let off: i64 = (steps.iter().filter(|step| i >= at(step)))
                .map(|step| step.slots)
                .sum();
            Seen {
                slot: frame.slot - off,
                ..frame
            }
        })
        .collect()
}

/// The axis up to the last slot both sides reached, at most `slots`: a
/// forward step ends the take that much earlier.
fn common_slots(picture: &[Seen], sound: &[Seen], first: i64, slots: usize) -> usize {
    let last = |side: &[Seen]| side.iter().map(|f| f.slot).max().unwrap_or(first);
    let reached = last(picture).min(last(sound)) - first;
    usize::try_from(reached).unwrap_or(0).min(slots)
}

fn report<T>(
    side: &[Frame<T>],
    on_axis: impl Fn(i64) -> Option<usize>,
    faults: &[(usize, FaultKind)],
) -> SideReport {
    let count = |kind| faults.iter().filter(|f| f.1 == kind).count() as u64;
    let kept = || side.iter().filter(|f| on_axis(f.slot).is_some());
    SideReport {
        frames: kept().count() as u64,
        missing: count(FaultKind::Missing),
        short: count(FaultKind::Short),
        doubled: count(FaultKind::Doubled),
        out_of_order: count(FaultKind::OutOfOrder),
        off_grid: count(FaultKind::OffGrid),
        arrival: kept().fold(None, |all, f| Some(Arrival::with(all, f.late_100ns))),
    }
}

#[cfg(test)]
#[path = "take_tests.rs"]
mod tests;
