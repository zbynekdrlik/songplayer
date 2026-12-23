//! The keeper's loop, over the [`System`] it runs on.

use sp_core::crash_restarts::{CrashEnd, code_text};

use crate::policy::{Ended, is_clean, next_streak, wait_s};

/// How long the old process's helpers have to go by themselves, seconds; the
/// keeper then ends them (their owner is dead).
pub const ORPHAN_S: u32 = 15;

/// How often it ends them, each time followed by another wait but the last:
/// 30 s after the first attempt the app is started whatever is left. One
/// output that stays taken is better than no app at all.
const ATTEMPTS: u32 = 3;

/// What the keeper asks of the PC.
pub trait System {
    /// A running app.
    type App;
    /// Waits, without limit, until `app`'s process has ended.
    fn wait_end(&mut self, app: Self::App) -> Ended;
    /// Windows logs this session off or shuts down.
    fn logging_off(&mut self) -> bool;
    /// An app runs that somebody else started.
    fn app_runs(&mut self) -> bool;
    /// The old process's helpers that still run; an error when they cannot be
    /// listed.
    fn helpers(&mut self) -> Result<Vec<String>, String>;
    /// Ends them.
    fn end_helpers(&mut self);
    /// Starts the app after crash `streak` of a row; `unrecorded` = the record
    /// lacks one of them.
    fn start(&mut self, streak: u32, unrecorded: bool) -> Result<Self::App, String>;
    fn sleep_1s(&mut self);
    fn now_ms(&mut self) -> i64;
    /// Keeps `end` where the app reads it at its next start; `false` = it
    /// could not.
    fn record(&mut self, end: CrashEnd) -> bool;
    fn log(&mut self, line: &str);
}

/// Watches `app` and every one started after it, until an end is planned, the
/// row of crashes is over, or somebody else takes over.
pub fn keep<S: System>(sys: &mut S, app: S::App) {
    let mut streak = 0;
    let mut unrecorded = false;
    let mut ended = sys.wait_end(app);
    loop {
        let code = ended.exit_code.map_or("unknown".to_string(), code_text);
        let ran_s = ended.ran_s;
        if is_clean(&ended) {
            let planned = ended.planned;
            return sys.log(&format!(
                "the app ended as planned (code {code}, announced: {planned})"
            ));
        }
        if let Some(why) = taken_over(sys) {
            return sys.log(&format!("the app ended (code {code}); {why}"));
        }
        streak = next_streak(streak, ran_s);
        let wait = wait_s(streak);
        let recorded = sys.record(CrashEnd {
            at_ms: ended.at_ms,
            exit_code: ended.exit_code,
            ran_s,
            streak,
            restart_in_s: wait,
        });
        unrecorded |= !recorded;
        let Some(wait) = wait else {
            return sys.log(&format!(
                "the app crashed (code {code}) after {ran_s} s, crash {streak} in a row: \
                 not started again"
            ));
        };
        sys.log(&format!(
            "the app crashed (code {code}) after {ran_s} s, crash {streak} in a row: \
             started again in {wait} s"
        ));
        if let Err(why) = wait_to_start(sys, wait) {
            return sys.log(&format!("not started again: {why}"));
        }
        ended = match sys.start(streak, unrecorded) {
            Ok(app) => {
                sys.log("the app is started again");
                sys.wait_end(app)
            }
            Err(e) => {
                sys.log(&format!("the app could not be started: {e}"));
                Ended {
                    exit_code: None,
                    planned: false,
                    at_ms: sys.now_ms(),
                    ran_s: 0,
                }
            }
        };
    }
}

/// Why this keeper has nothing more to do.
fn taken_over<S: System>(sys: &mut S) -> Option<&'static str> {
    if sys.logging_off() {
        Some("Windows logs off")
    } else if sys.app_runs() {
        Some("another one runs already")
    } else {
        None
    }
}

/// Waits `wait` seconds and then for the helpers of the old process to go;
/// an error when the start is not wanted any more.
fn wait_to_start<S: System>(sys: &mut S, wait: u32) -> Result<(), &'static str> {
    for _ in 0..wait {
        sys.sleep_1s();
        taken_over(sys).map_or(Ok(()), Err)?;
    }
    for _ in 0..ATTEMPTS {
        for _ in 0..ORPHAN_S {
            if left_over(sys).is_none() {
                return Ok(());
            }
            sys.sleep_1s();
            taken_over(sys).map_or(Ok(()), Err)?;
        }
        if let Some(left) = left_over(sys) {
            sys.log(&format!("still running, ended now: {left}"));
            sys.end_helpers();
        }
    }
    if let Some(left) = left_over(sys) {
        sys.log(&format!("started all the same, still running: {left}"));
    }
    Ok(())
}

/// The old process's helpers that still run, or why they cannot be listed.
fn left_over<S: System>(sys: &mut S) -> Option<String> {
    let left = sys.helpers().unwrap_or_else(|e| vec![e]);
    (!left.is_empty()).then(|| left.join(", "))
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
