//! The grid rule of an input thread: wait, service, catch up, resync, re-latch.

use sp_core::genlock::{
    GENLOCK_GRID_FPS, floor_boundary_100ns, interval_100ns, strict_next_boundary_100ns,
};

use super::*;

/// 2026-09 in 100 ns since the epoch.
const T0: i64 = 17_900_000_000_000_000;

/// The k-th grid boundary after `floor(T0)` (`b(0)` = `floor(T0)`).
fn b(k: usize) -> i64 {
    let mut x = floor_boundary_100ns(T0, GENLOCK_GRID_FPS);
    for _ in 0..k {
        x = strict_next_boundary_100ns(x, GENLOCK_GRID_FPS);
    }
    x
}

#[test]
fn grid_step_waits_services_catches_up_resyncs_and_relatches() {
    let slot = interval_100ns(GENLOCK_GRID_FPS);
    assert_eq!(INPUT_RELATCH_100NS, 666_666);
    // Before the next boundary: wait exactly until it.
    assert_eq!(
        grid_step(b(5) + 1_000, b(5)),
        InputGridStep::Wait(b(6) - b(5) - 1_000)
    );
    assert_eq!(grid_step(b(6) - 1, b(5)), InputGridStep::Wait(1));
    // On it: service it.
    let on = InputGridStep::Service {
        boundary: b(6),
        resync: false,
    };
    assert_eq!(grid_step(b(6), b(5)), on);
    // Up to 8 boundaries behind: catch up one by one.
    assert_eq!(grid_step(b(14), b(5)), on);
    assert_eq!(grid_step(b(14) + slot / 2, b(5)), on);
    // More than 8 behind: resync on the current floor.
    assert_eq!(
        grid_step(b(15), b(5)),
        InputGridStep::Service {
            boundary: b(15),
            resync: true
        }
    );
    // A next boundary exactly two slots ahead still waits; further re-latches.
    assert_eq!(
        grid_step(b(6) - INPUT_RELATCH_100NS, b(5)),
        InputGridStep::Wait(INPUT_RELATCH_100NS)
    );
    assert_eq!(
        grid_step(b(6) - INPUT_RELATCH_100NS - 1, b(5)),
        InputGridStep::Relatch
    );
}
