//! When a picture is due at a boundary (#381).
//!
//! A picture's time is a whole ms: rounded DOWN by the Windows reader, or to
//! the nearest by the file itself (a WebM stream in an MP4). Two rounded times
//! differ from the real distance by up to 1 ms either way. After a seek, a
//! resume or a lag re-anchor the first picture lands exactly ON a boundary
//! (`land_origin_on_grid`), so a 30 fps file's later ones came out up to 1 ms
//! after theirs: one in three waited a slot and pushed the next one out
//! (154, 155, 155, 157, 158, 158).
//!
//! So once the map is landed a picture is due up to [`ROUNDING_100NS`] before
//! its time. A rate that drifts through the grid (29.97, 59.94 fps) crosses
//! that edge too, jumping to and fro within the same 1 ms; the edge therefore
//! has two sides: once a picture came out later than that, the next ones are
//! due at their own time again, until one reaches its boundary.
//!
//! Two kinds of picture are due at their own time, as before:
//!
//! - the first one of a map: the sound is anchored on the boundary it is shown
//!   at, so no sample of it moves;
//! - one that is blended toward (#251: 23.976, 24, 25 fps): missing its
//!   boundary by under 1 ms it is already shown there, at 250/256 or more.

use super::pacer_blend::is_blended_gap;
use super::{PacedFrame, Pacer};

/// How far apart two whole-ms times and their real distance can be (100 ns).
pub(super) const ROUNDING_100NS: i64 = 10_000;

/// The side of the edge the pictures are on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DueEdge {
    /// Due at its own time.
    #[default]
    AtItsTime,
    /// Due up to [`ROUNDING_100NS`] before it.
    Rounded,
}

impl DueEdge {
    /// Whether a picture `wait` (100 ns) short of its time at the boundary is
    /// due there. One close to the edge chooses the side for the next.
    pub(super) fn is_due(&mut self, wait: i64) -> bool {
        let due = match self {
            Self::AtItsTime => wait <= 0,
            Self::Rounded => wait <= ROUNDING_100NS,
        };
        if wait.abs() <= 2 * ROUNDING_100NS {
            *self = if due { Self::Rounded } else { Self::AtItsTime };
        }
        due
    }
}

impl Pacer {
    /// Whether `frame` is due at `boundary_100ns`, after the picture `before`
    /// it (one due there too, else the last one shown).
    pub(super) fn is_due(
        &mut self,
        frame: &PacedFrame,
        before: Option<&PacedFrame>,
        boundary_100ns: i64,
    ) -> bool {
        // An item's first picture (#381) is rounded toward 0: the next one then
        // lands at its boundary or under 100 ns before it, never after.
        let pts = frame.pts_100ns();
        let wait = self.wall_start_100ns.saturating_add(pts) - boundary_100ns;
        let before = before.or(self.last_frame.as_ref());
        let blended =
            before.is_some_and(|b| is_blended_gap(pts - b.pts_100ns(), self.interval_100ns));
        if blended || !self.av.is_anchored() {
            return wait <= 0;
        }
        self.av.due_edge.is_due(wait)
    }
}

#[cfg(test)]
mod tests {
    use super::DueEdge::{self, AtItsTime, Rounded};

    /// What a picture `wait` short of its time does on each side of the edge:
    /// whether it is due, and the side after it.
    #[test]
    fn the_edge_has_two_sides() {
        let table = [
            (-20_001, (true, AtItsTime), (true, Rounded)),
            (-20_000, (true, Rounded), (true, Rounded)),
            (0, (true, Rounded), (true, Rounded)),
            (1, (false, AtItsTime), (true, Rounded)),
            (10_000, (false, AtItsTime), (true, Rounded)),
            (10_001, (false, AtItsTime), (false, AtItsTime)),
            (20_000, (false, AtItsTime), (false, AtItsTime)),
            (20_001, (false, AtItsTime), (false, Rounded)),
        ];
        let ask = |mut edge: DueEdge, wait| (edge.is_due(wait), edge);
        for (wait, at_its_time, rounded) in table {
            assert_eq!(ask(AtItsTime, wait), at_its_time, "{wait}");
            assert_eq!(ask(Rounded, wait), rounded, "{wait}");
        }
    }
}
