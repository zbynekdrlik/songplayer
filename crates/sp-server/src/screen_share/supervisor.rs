//! #364 / #429: keeps a receiver program (UxPlay for the iPhone, `sp-cast`
//! for Win+K and Android) to the settings.
//!
//! [`Supervisor::step`], pure over a [`Launcher`]: runs the receiver while its
//! switch is on, stops it when the switch goes off or its name / PIN change
//! (then starts it again with them, once the killed one reported its exit — at
//! most [`STOP_WAIT`], then it is killed again and left), and starts it again
//! after an exit with the ASIO host's backoff (2 / 10 / 30 / 60 … s, a run of
//! 60 s resets it).

use tracing::{info, warn};

use crate::audio_host::restart::after_host_end;

/// What a receiver should run with now (from the settings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub enabled: bool,
    pub name: String,
    /// Empty for a receiver that asks for none.
    pub pin: String,
}

/// Which receiver a [`Supervisor`] keeps.
#[derive(Clone, Copy, Debug)]
pub struct Program {
    /// The first word of its log lines.
    pub tag: &'static str,
    pub name: &'static str,
    /// Its command line.
    pub args: fn(&Wanted) -> Vec<String>,
}

/// A running receiver.
pub trait Running: Send {
    /// `Some(why)` once it has exited.
    fn exited(&mut self) -> Option<String>;
    /// Stop it (a kill; nothing waits).
    fn stop(&mut self);
    fn pid(&self) -> u32;
}

/// Starts the receiver with `args`; an error names why it could not.
pub trait Launcher: Send {
    fn launch(&mut self, args: &[String]) -> Result<Box<dyn Running>, String>;
}

/// The supervisor's state on the status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChildStatus {
    /// `off` | `running` | `waiting`
    pub state: &'static str,
    pub reason: Option<String>,
    pub pid: Option<u32>,
    pub starts: u64,
    pub exits: u64,
}

/// How long a receiver killed for changed settings may take to exit before
/// it is killed again and the next one starts anyway (100 ns: 5 s). Until
/// it exits it may still hold its ports (UxPlay: TCP 7000, mDNS).
pub const STOP_WAIT: i64 = 50_000_000;

/// See the module doc. Instants are 100 ns.
pub struct Supervisor {
    program: Program,
    running: Option<(Box<dyn Running>, Wanted, i64)>,
    /// A receiver killed for changed settings, and when, until it exited.
    stopping: Option<(Box<dyn Running>, i64)>,
    /// What the last start (or the run that ended) was made with: a change
    /// while waiting ends the wait.
    tried: Option<Wanted>,
    failures: u32,
    next_start: i64,
    pub status: ChildStatus,
}

impl Supervisor {
    pub fn new(program: Program) -> Self {
        Self {
            program,
            running: None,
            stopping: None,
            tried: None,
            failures: 0,
            next_start: 0,
            status: ChildStatus {
                state: "off",
                ..ChildStatus::default()
            },
        }
    }

    /// One pass (every ~1 s): `now` 100 ns.
    pub fn step(&mut self, wanted: &Wanted, now: i64, launcher: &mut dyn Launcher) {
        if !self.stopped_one_gone(now) {
            self.status.state = if wanted.enabled { "waiting" } else { "off" };
            return;
        }
        if let Some((child, ran_with, since)) = self.running.as_mut() {
            if let Some(why) = child.exited() {
                warn!(why = %why, "{}: {} exited", self.program.tag, self.program.name);
                let ran = now - *since;
                self.running = None;
                self.status.exits += 1;
                let (failures, wait) = after_host_end(self.failures, ran);
                self.failures = failures;
                self.next_start = now + wait;
                self.status.state = "waiting";
                self.status.reason = Some(format!("{} exited: {why}", self.program.name));
                self.status.pid = None;
            } else if !wanted.enabled || ran_with != wanted {
                info!(
                    enabled = wanted.enabled,
                    "{}: stopping {} (the settings changed)", self.program.tag, self.program.name
                );
                child.stop();
                self.stopping = self.running.take().map(|(child, _, _)| (child, now));
                self.status.pid = None;
                self.status.state = if wanted.enabled { "waiting" } else { "off" };
                self.status.reason = None;
                self.failures = 0;
                // nothing failed: no backoff, only the killed one's exit
                self.tried = None;
                self.next_start = now;
                return;
            } else {
                return;
            }
        }
        if !wanted.enabled {
            self.status.state = "off";
            self.status.reason = None;
            return;
        }
        if self.tried.as_ref().is_some_and(|t| t != wanted) {
            // other settings than the failed ones: no reason to wait
            self.failures = 0;
            self.next_start = now;
        }
        if now < self.next_start {
            // on again inside a wait: say so, never "off"
            self.status.state = "waiting";
            return;
        }
        self.tried = Some(wanted.clone());
        let args = (self.program.args)(wanted);
        match launcher.launch(&args) {
            Ok(child) => {
                info!(pid = child.pid(), name = %wanted.name, "{}: {} started", self.program.tag, self.program.name);
                self.status.starts += 1;
                self.status.state = "running";
                self.status.reason = None;
                self.status.pid = Some(child.pid());
                self.running = Some((child, wanted.clone(), now));
            }
            Err(why) => {
                warn!(why = %why, "{}: {} could not be started", self.program.tag, self.program.name);
                let (failures, wait) = after_host_end(self.failures, 0);
                self.failures = failures;
                self.next_start = now + wait;
                self.status.state = "waiting";
                self.status.reason = Some(why);
            }
        }
    }

    /// The receiver killed for changed settings is gone: it reported its exit,
    /// or [`STOP_WAIT`] passed (then it is killed again and left).
    fn stopped_one_gone(&mut self, now: i64) -> bool {
        let Some((child, since)) = self.stopping.as_mut() else {
            return true;
        };
        if let Some(why) = child.exited() {
            info!(why = %why, "{}: the stopped {} exited", self.program.tag, self.program.name);
        } else if now - *since < STOP_WAIT {
            return false;
        } else {
            warn!(
                "{}: the stopped {} did not exit in 5 s — killed again, started anew",
                self.program.tag, self.program.name
            );
            child.stop();
        }
        self.stopping = None;
        true
    }

    /// Stop it for good (the shutdown).
    pub fn stop(&mut self) {
        if let Some((mut child, _, _)) = self.running.take() {
            child.stop();
        }
        if let Some((mut child, _)) = self.stopping.take() {
            child.stop();
        }
        self.status.state = "off";
        self.status.pid = None;
    }
}

#[cfg(test)]
#[path = "supervisor_tests.rs"]
mod tests;
