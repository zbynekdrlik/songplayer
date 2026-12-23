//! The keeper's loop, over the [`System`] it runs on.

use sp_core::crash_restarts::{CrashEnd, code_text};

use crate::policy::{Ended, is_clean, next_streak, wait_s};

/// How long the old process's helpers have to go by themselves, seconds; the
/// keeper then ends them (their owner is dead) and goes on waiting.
pub const ORPHAN_S: u32 = 15;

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
    /// Starts the app after crash `streak` of a row.
    fn start(&mut self, streak: u32) -> Result<Self::App, String>;
    fn sleep_1s(&mut self);
    fn now_ms(&mut self) -> i64;
    /// Keeps `end` where the app reads it at its next start.
    fn record(&mut self, end: CrashEnd);
    fn log(&mut self, line: &str);
}

/// Watches `app` and every one started after it, until an end is planned, the
/// row of crashes is over, or somebody else takes over.
pub fn keep<S: System>(sys: &mut S, app: S::App) {
    let mut streak = 0;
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
        sys.record(CrashEnd {
            at_ms: ended.at_ms,
            exit_code: ended.exit_code,
            ran_s,
            streak,
            restart_in_s: wait,
        });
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
        ended = match sys.start(streak) {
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

/// Waits `wait` seconds and then until no helper of the old process is left;
/// an error when the start is not wanted any more.
fn wait_to_start<S: System>(sys: &mut S, wait: u32) -> Result<(), &'static str> {
    for _ in 0..wait {
        sys.sleep_1s();
        taken_over(sys).map_or(Ok(()), Err)?;
    }
    for waited in 0u32.. {
        let left = sys.helpers().unwrap_or_else(|e| vec![e]);
        if left.is_empty() {
            break;
        }
        if waited % 60 == ORPHAN_S {
            sys.log(&format!("still running, ended now: {}", left.join(", ")));
            sys.end_helpers();
        }
        sys.sleep_1s();
        taken_over(sys).map_or(Ok(()), Err)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
