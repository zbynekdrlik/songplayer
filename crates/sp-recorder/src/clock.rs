//! A step of the fleet clock inside a take.
//!
//! When the PC's clock steps, SongPlayer goes on without a break and only
//! relabels (`fleet_shift`): picture and sound jump by the same slots at the
//! same place, and every later stamp is off by the step. A pair of boundaries
//! that was never sent leaves the same hole in both sides, so the jump alone
//! proves nothing. The arrival does: it is read on a clock that never steps,
//! and only a clock step moves "arrival minus stamp" for good.

use sp_core::genlock::GENLOCK_GRID_FPS;

use crate::report::ClockStep;

/// How far the measured step may lie outside what the jump allows, and the
/// smallest step told from arrival jitter: a quarter of a slot, 8 ms.
const SLACK_SLOTS: f64 = 0.25;

/// One arrived frame: its stamp's slot, and arrival minus stamp, 100 ns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrived {
    pub slot: i64,
    pub late_100ns: i64,
}

/// One side's break in the row of slots: frame `at` does not follow the one
/// before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Break {
    at: usize,
    from: i64,
    to: i64,
}

fn breaks(side: &[Arrived]) -> Vec<Break> {
    side.windows(2)
        .enumerate()
        .filter(|(_, pair)| pair[1].slot != pair[0].slot + 1)
        .map(|(i, pair)| Break {
            at: i + 1,
            from: pair[0].slot,
            to: pair[1].slot,
        })
        .collect()
}

/// The jumps both sides made between the same two slots, in order.
fn common(picture: &[Break], sound: &[Break]) -> Vec<(Break, Break)> {
    let mut rest = sound.iter();
    picture
        .iter()
        .filter_map(|&p| {
            let mut ahead = rest.clone();
            let s = *ahead.find(|s| (s.from, s.to) == (p.from, p.to))?;
            rest = ahead;
            Some((p, s))
        })
        .collect()
}

/// By how many slots the stamps moved against the arrivals between two runs
/// of frames. The least late frame of a run is its transport alone, so frames
/// that came late on either side do not count.
fn moved_slots(before: &[Arrived], after: &[Arrived]) -> Option<f64> {
    let least = |run: &[Arrived]| run.iter().map(|f| f.late_100ns).min();
    Some((least(before)? - least(after)?) as f64 * GENLOCK_GRID_FPS as f64 / 1e7)
}

/// A step S that makes the next stamp `advance` slots newer lies between
/// `advance - 1` and `advance` slots: the boundary after it comes early by
/// the part of S that is no whole slot.
fn is_step(advance: i64, moved: f64) -> bool {
    let most = advance as f64;
    moved.abs() >= SLACK_SLOTS && moved >= most - 1.0 - SLACK_SLOTS && moved <= most + SLACK_SLOTS
}

/// A found step: from frame `picture_at` / `sound_at` on, the stamps are
/// `slots` too new.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    pub picture_at: usize,
    pub sound_at: usize,
    pub slots: i64,
    /// The slot the step came after.
    pub after: i64,
    pub ms: f64,
}

impl Found {
    /// For the report of an axis that starts at slot `first`.
    pub fn on_axis(&self, first: i64) -> ClockStep {
        ClockStep {
            t_s: (self.after + 1 - first) as f64 / GENLOCK_GRID_FPS as f64,
            ms: self.ms,
        }
    }
}

/// The clock steps of a take, both sides in order of arrival.
pub fn steps(picture: &[Arrived], sound: &[Arrived]) -> Vec<Found> {
    let jumps = common(&breaks(picture), &breaks(sound));
    let mut found: Vec<Found> = Vec::new();
    for (i, &(p, s)) in jumps.iter().enumerate() {
        let (p_since, s_since) = found.last().map_or((0, 0), |f| (f.picture_at, f.sound_at));
        let (p_until, s_until) = jumps
            .get(i + 1)
            .map_or((picture.len(), sound.len()), |next| (next.0.at, next.1.at));
        let advance = p.to - p.from;
        let moved = [
            moved_slots(&picture[p_since..p.at], &picture[p.at..p_until]),
            moved_slots(&sound[s_since..s.at], &sound[s.at..s_until]),
        ];
        if let [Some(by_picture), Some(by_sound)] = moved
            && is_step(advance, by_picture)
            && is_step(advance, by_sound)
        {
            found.push(Found {
                picture_at: p.at,
                sound_at: s.at,
                slots: advance - 1,
                after: p.from,
                ms: (by_picture * 1e4 / GENLOCK_GRID_FPS as f64).round() / 10.0,
            });
        }
    }
    found
}

#[cfg(test)]
#[path = "clock_tests.rs"]
mod tests;
