//! What an end of the app means.

use sp_core::crash_restarts::{SETTLED_S, WAITS_S};

/// `DBG_TERMINATE_PROCESS`: how Windows ends a process at a log-off.
pub const LOG_OFF_CODE: u32 = 0x4001_0004;

/// The end of the app's process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended {
    /// `None` when it could not be read.
    pub exit_code: Option<u32>,
    /// The app said before that it ends (tray Exit).
    pub planned: bool,
    /// UTC ms.
    pub at_ms: i64,
    pub ran_s: u64,
}

/// A process that ran from `created` to `exited` (FILETIMEs: 100 ns since
/// 1601): when it ended (UTC ms) and how long it ran (seconds).
pub fn life(created: u64, exited: u64) -> (i64, u64) {
    const UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;
    let at_ms = exited.saturating_sub(UNIX_EPOCH_100NS) / 10_000;
    (at_ms as i64, exited.saturating_sub(created) / 10_000_000)
}

/// Whether nothing is to be done about it.
pub fn is_clean(ended: &Ended) -> bool {
    ended.planned || matches!(ended.exit_code, Some(0 | LOG_OFF_CODE))
}

/// The place in the row of crashes of one after `before` others.
pub fn next_streak(before: u32, ran_s: u64) -> u32 {
    if ran_s >= SETTLED_S { 1 } else { before + 1 }
}

/// The wait before the restart after crash `streak` (from 1) of a row; `None`
/// = no more restarts.
pub fn wait_s(streak: u32) -> Option<u32> {
    WAITS_S.get(streak.checked_sub(1)? as usize).copied()
}

/// Whether one of the `listed` apps is not the one that `ended`.
pub fn another_runs(listed: &[u32], ended: Option<u32>) -> bool {
    listed.iter().any(|pid| Some(*pid) != ended)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ended(exit_code: Option<u32>, planned: bool) -> Ended {
        Ended {
            exit_code,
            planned,
            at_ms: 1,
            ran_s: 1,
        }
    }

    #[test]
    fn a_life_is_read_from_windows_times() {
        // 2026-12-23T00:00:00Z = 1 798 012 800 s after 1970.
        let exited = 116_444_736_000_000_000 + 1_798_012_800 * 10_000_000;
        assert_eq!(
            life(exited - 90 * 10_000_000, exited),
            (1_798_012_800_000, 90)
        );
    }

    #[test]
    fn only_a_planned_end_a_zero_or_a_log_off_is_clean() {
        assert!(is_clean(&ended(Some(0), false)));
        assert!(is_clean(&ended(Some(0x4001_0004), false)));
        assert!(is_clean(&ended(Some(0xC000_0005), true)));
        assert!(is_clean(&ended(None, true)));
        assert!(!is_clean(&ended(Some(1), false)));
        assert!(!is_clean(&ended(Some(0xC000_0005), false)));
        assert!(!is_clean(&ended(None, false)));
    }

    #[test]
    fn ten_minutes_of_running_end_a_row_of_crashes() {
        assert_eq!(next_streak(0, 5), 1);
        assert_eq!(next_streak(3, 599), 4);
        assert_eq!(next_streak(3, 600), 1);
    }

    #[test]
    fn the_wait_grows_and_then_there_is_none() {
        let waits: Vec<_> = (0..=6).map(wait_s).collect();
        assert_eq!(
            waits,
            [None, Some(2), Some(5), Some(15), Some(60), Some(300), None]
        );
    }

    #[test]
    fn only_the_app_seen_to_end_is_not_another_one() {
        assert!(!another_runs(&[], None));
        assert!(!another_runs(&[7], Some(7)));
        assert!(another_runs(&[7, 8], Some(7)));
        assert!(another_runs(&[7], None), "nobody saw it end");
    }
}
