//! The grid rule of an input thread: a thread that is no playlist's pacer and
//! offers the program bus one pair per genlock boundary, on its own clock
//! (the screen share's `share-input`, `screen_share/input.rs`). Pure.

use sp_core::genlock::{
    GENLOCK_GRID_FPS, UNITS_PER_SECOND, floor_boundary_100ns, lag_over_catchup_bound_100ns,
    strict_next_boundary_100ns,
};

/// A normal wait is at most one grid slot; a boundary further ahead than two
/// slots means the clock stepped backward — re-latch onto the grid.
pub const INPUT_RELATCH_100NS: i64 = 2 * (UNITS_PER_SECOND / GENLOCK_GRID_FPS);

/// One step of an input's grid loop at `now_100ns`, `last_100ns` being the
/// last boundary serviced (or the grid floor it started from).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputGridStep {
    /// Sleep this long (100 ns) — the next boundary is not reached yet.
    Wait(i64),
    /// The next boundary is more than [`INPUT_RELATCH_100NS`] ahead: the clock
    /// stepped backward, start over from the current grid floor.
    Relatch,
    /// Service `boundary`; `resync` = more than 8 boundaries were missed and
    /// skipped (never a catch-up burst of old boundaries).
    Service { boundary: i64, resync: bool },
}

/// The pacer's grid rule for an input thread (`genlock_emit_gate_100ns`'s
/// exact-grid catch-up + resync, with its own backward-step re-latch): the
/// boundary after the last one serviced, caught up one by one while at most 8
/// behind, resynced on the current floor beyond that.
pub fn grid_step(now_100ns: i64, last_100ns: i64) -> InputGridStep {
    let target = strict_next_boundary_100ns(last_100ns, GENLOCK_GRID_FPS);
    let wait = target - now_100ns;
    if wait > INPUT_RELATCH_100NS {
        return InputGridStep::Relatch;
    }
    if wait > 0 {
        return InputGridStep::Wait(wait);
    }
    let floor = floor_boundary_100ns(now_100ns, GENLOCK_GRID_FPS);
    // The pacer's exact-grid rule: STEP the grid (slots are 333_333 or 333_334
    // wide), never divide by a nominal interval.
    if lag_over_catchup_bound_100ns(target, floor, GENLOCK_GRID_FPS) {
        return InputGridStep::Service {
            boundary: floor,
            resync: true,
        };
    }
    InputGridStep::Service {
        boundary: target,
        resync: false,
    }
}

#[cfg(test)]
#[path = "input_grid_tests.rs"]
mod tests;
