//! The two command lines: the app's to the keeper, the keeper's to the app.

use std::path::PathBuf;

/// What the app tells its keeper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watch {
    /// The app's process id.
    pub pid: u32,
    /// When that process was created (a FILETIME): an id is used again.
    pub created: u64,
    /// The app's data folder.
    pub data_dir: PathBuf,
    /// The run: one planned start and every restart after its crashes.
    pub run: i64,
}

impl Watch {
    /// The arguments [`watch`] reads.
    pub fn to_args(&self) -> Vec<String> {
        vec![
            "--pid".to_string(),
            self.pid.to_string(),
            "--created".to_string(),
            self.created.to_string(),
            "--data".to_string(),
            self.data_dir.display().to_string(),
            RUN.to_string(),
            self.run.to_string(),
        ]
    }
}

/// The value after `name`.
fn value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == name)?;
    args.iter().skip(at).nth(1).map(String::as_str)
}

/// The keeper's arguments; `None` when one is missing or is no number.
pub fn watch(args: &[String]) -> Option<Watch> {
    Some(Watch {
        pid: value(args, "--pid")?.parse().ok()?,
        created: value(args, "--created")?.parse().ok()?,
        data_dir: PathBuf::from(value(args, "--data")?),
        run: run(args)?,
    })
}

/// The run's id, the app's to the keeper and back at every restart.
const RUN: &str = "--run";

/// The run this process belongs to; `None` when nobody told it one.
pub fn run(args: &[String]) -> Option<i64> {
    value(args, RUN)?.parse().ok()
}

/// What the keeper adds to the app's command line: the crash's place in its
/// row.
const RESTARTED: &str = "--restarted";

/// Added when a crash of the row could not be written to the record: the app
/// tells it, the record cannot.
const UNRECORDED: &str = "--unrecorded";

pub fn restarted_args(streak: u32, run: i64, unrecorded: bool) -> Vec<String> {
    let mut args = vec![
        RESTARTED.to_string(),
        streak.to_string(),
        RUN.to_string(),
        run.to_string(),
    ];
    args.extend(unrecorded.then(|| UNRECORDED.to_string()));
    args
}

/// Whether the keeper told the app that the record lacks a crash.
pub fn unrecorded(args: &[String]) -> bool {
    args.iter().any(|a| a == UNRECORDED)
}

/// The app's arguments: `Some(streak)` when the keeper started it (and so
/// watches it already), `None` for every other start.
pub fn restarted(args: &[String]) -> Option<u32> {
    value(args, RESTARTED)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn the_keeper_reads_what_the_app_wrote() {
        let told = Watch {
            pid: 4321,
            created: 133_800_000_000_000_000,
            data_dir: PathBuf::from("C:/Program Data/SongPlayer"),
            run: 1_800_000_000_000,
        };
        assert_eq!(watch(&told.to_args()), Some(told));
    }

    #[test]
    fn a_missing_or_wrong_argument_is_refused() {
        assert_eq!(watch(&[]), None);
        assert_eq!(
            watch(&strings(&[
                "--pid",
                "1",
                "--created",
                "2",
                "--run",
                "3",
                "--data"
            ])),
            None
        );
        assert_eq!(
            watch(&strings(&[
                "--pid",
                "x",
                "--created",
                "2",
                "--run",
                "3",
                "--data",
                "d"
            ])),
            None
        );
        assert_eq!(
            watch(&strings(&["--pid", "1", "--created", "2", "--data", "d"])),
            None
        );
    }

    #[test]
    fn the_app_knows_a_start_by_the_keeper() {
        for lost in [false, true] {
            let args = restarted_args(3, 77, lost);
            assert_eq!((restarted(&args), unrecorded(&args)), (Some(3), lost));
            assert_eq!(run(&args), Some(77));
        }
        assert!(!unrecorded(&[]));
        assert_eq!(restarted(&[]), None);
        assert_eq!(restarted(&strings(&["--restarted"])), None);
    }
}
