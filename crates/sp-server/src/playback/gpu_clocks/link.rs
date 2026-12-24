//! #317: SongPlayer's end of the GPU clock helper (`helper.rs`): starts it
//! while the switch is on or a lock is still owed, tells it the inputs once
//! a step, publishes what it answers, and ends it. Runs on the `gpu-clocks`
//! thread, which is all that ever waits for the helper.
//!
//! **A helper that is lost** (it died, as NVML makes it during a reset of the
//! display driver; it did not answer for `hung_after`; it said something that
//! is no [`Reply`]; it could not be started) is one WARN, with the exit code
//! when it died, the status' `error`, and a new helper after a wait that
//! doubles ([`Backoff`]). The new one takes over the clocks the lost one may
//! have left fixed (`owed`). A process that does not go away when it is
//! killed (stuck in the driver) is waited for before the next one starts, so
//! two never set the clocks at once.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use sp_core::gpu_clocks::{GpuClocksState, GpuClocksStatus};
use tracing::{info, warn};

use super::hold::{RETRY_MAX, SETTLED, Stall, StallWatch};
use super::wire::Reply;
use super::worker::Inputs;
use super::{EXIT_WAIT, GpuClocksStore, log, now_ms};

/// How long after the first loss a new helper is started: the driver's reset
/// that ends it takes a few seconds.
pub const RESTART_FIRST: Duration = Duration::from_secs(5);

/// How long a lost helper has to be gone before it is left behind.
const GONE_WAIT: Duration = Duration::from_secs(1);

/// The longest line a helper may say, bytes.
const MAX_LINE: u64 = 65_536;

/// How a helper ended.
pub struct Exit {
    pub clean: bool,
    pub code: String,
}

/// The process of a helper (a thread in some tests).
pub trait Process {
    /// How it ended, once it has; never waits.
    fn exited(&mut self) -> Option<Exit>;
    /// Ends it; never waits.
    fn kill(&mut self);
}

impl Process for Child {
    fn exited(&mut self) -> Option<Exit> {
        match self.try_wait() {
            Ok(status) => status.map(|s| Exit {
                clean: s.success(),
                code: s.to_string(),
            }),
            Err(e) => Some(Exit {
                clean: false,
                code: format!("its exit code cannot be read: {e}"),
            }),
        }
    }

    fn kill(&mut self) {
        // An error = it has ended already.
        let _ = Child::kill(self);
    }
}

/// A helper just started.
pub struct Started {
    pub input: Box<dyn Write + Send>,
    pub output: Box<dyn Read + Send>,
    pub process: Box<dyn Process + Send>,
}

/// Starts `command` as a helper: piped, with no window, at normal priority
/// (never SongPlayer's), and in no job object: it frees the clocks and ends
/// by itself when SongPlayer is gone.
pub fn start(mut command: Command) -> Result<Started, String> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    no_window(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("starting {} failed: {e}", command.get_program().display()))?;
    let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("the helper has no pipes".to_string());
    };
    Ok(Started {
        input: Box::new(input),
        output: Box::new(output),
        process: Box::new(child),
    })
}

/// No console window, normal priority.
#[cfg(windows)]
#[cfg_attr(test, mutants::skip)] // Windows glue
fn no_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, NORMAL_PRIORITY_CLASS};
    command.creation_flags(CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS);
}

/// When a lost helper is started again: `first` later, then each time twice
/// as long, at most [`RETRY_MAX`]; one that ran [`SETTLED`] starts anew.
struct Backoff {
    first: Duration,
    next: Duration,
    until: Option<Instant>,
}

impl Backoff {
    fn new(first: Duration) -> Self {
        Self {
            first,
            next: first,
            until: None,
        }
    }

    fn due(&self, now: Instant) -> bool {
        self.until.is_none_or(|until| now >= until)
    }

    /// A helper that `ran` so long was lost at `now`; the wait.
    fn lost(&mut self, now: Instant, ran: Duration) -> Duration {
        if ran >= SETTLED {
            self.next = self.first;
        }
        let wait = self.next;
        self.until = Some(now + wait);
        self.next = (wait * 2).min(RETRY_MAX);
        wait
    }

    fn reset(&mut self) {
        *self = Self::new(self.first);
    }
}

/// The running helper.
struct Link {
    input: Box<dyn Write>,
    replies: Receiver<Result<Reply, String>>,
    process: Box<dyn Process>,
    started: Instant,
    /// When it last answered (at first: started).
    heard: Instant,
    stall: StallWatch,
}

/// Why a helper is lost.
enum Loss {
    /// It ended, or closed its stdout.
    Gone,
    /// It has not answered for so long.
    Hung(Duration),
    /// It said something else than a reply.
    Rubbish(String),
}

/// The helper over `launch`, which starts one (told whether it takes over
/// clocks that may be fixed).
pub struct Supervisor<L> {
    launch: L,
    store: &'static GpuClocksStore,
    hung_after: Duration,
    backoff: Backoff,
    link: Option<Link>,
    /// A killed helper that is not gone yet.
    dying: Option<Box<dyn Process>>,
    /// The switch at the last step.
    enabled: bool,
    /// The clocks may be fixed.
    owed: bool,
}

impl<L: FnMut(bool) -> Result<Started, String>> Supervisor<L> {
    pub fn new(
        launch: L,
        store: &'static GpuClocksStore,
        hung_after: Duration,
        restart_first: Duration,
    ) -> Self {
        Self {
            launch,
            store,
            hung_after,
            backoff: Backoff::new(restart_first),
            link: None,
            dying: None,
            enabled: false,
            owed: false,
        }
    }

    /// One step: hears the helper, starts or ends it, tells it `inputs`.
    pub fn step(&mut self, inputs: Inputs) {
        if inputs.enabled != self.enabled {
            self.enabled = inputs.enabled;
            self.backoff.reset();
        }
        self.hear();
        if !self.enabled && !self.owed {
            self.end();
            self.store.set_hung(None);
            self.say(GpuClocksState::Off, None);
            return;
        }
        if self.link.is_none() && self.backoff.due(Instant::now()) && self.last_is_gone() {
            self.start();
        }
        if let Some(link) = self.link.as_mut() {
            // It cannot fill the pipe: a helper that does not read is lost
            // after `hung_after`. A failed write = it ended: heard next.
            let mut line = serde_json::to_vec(&inputs).unwrap_or_default();
            line.push(b'\n');
            let _ = link.input.write_all(&line);
        }
    }

    /// SongPlayer ends: the helper frees the clocks and ends, and one is
    /// started for that when a lost one may have left them fixed.
    pub fn finish(&mut self) {
        self.hear();
        if self.link.is_none() && self.owed && self.last_is_gone() {
            self.start();
        }
        self.end();
    }

    /// Takes in what the helper said since the last step.
    fn hear(&mut self) {
        while let Some(link) = self.link.as_mut() {
            match link.replies.try_recv() {
                Ok(Ok(reply)) => {
                    link.heard = Instant::now();
                    self.take(reply);
                }
                Ok(Err(rubbish)) => return self.lose(Loss::Rubbish(rubbish)),
                Err(TryRecvError::Disconnected) => return self.lose(Loss::Gone),
                Err(TryRecvError::Empty) => {
                    if link.process.exited().is_some() {
                        return self.lose(Loss::Gone);
                    }
                    let age = link.heard.elapsed();
                    if let Stall::Hung { .. } = link.stall.check(age, self.hung_after) {
                        self.lose(Loss::Hung(age));
                    }
                    return;
                }
            }
        }
    }

    fn take(&mut self, reply: Reply) {
        self.owed = reply.owed;
        self.store.publish(reply.status);
        self.store.set_hung(None);
        reply.events.iter().for_each(log);
    }

    fn start(&mut self) {
        let started = (self.launch)(self.owed).and_then(|started| {
            let (say, replies) = channel();
            let output = started.output;
            std::thread::Builder::new()
                .name("gpu-clocks-read".to_string())
                .spawn(move || read_replies(output, &say))
                .map_err(|e| format!("its reader did not start: {e}"))?;
            let now = Instant::now();
            Ok(Link {
                input: started.input,
                replies,
                process: started.process,
                started: now,
                heard: now,
                stall: StallWatch::default(),
            })
        });
        match started {
            Ok(link) => {
                self.link = Some(link);
                // With the switch on it may fix them before its first word.
                self.owed |= self.enabled;
                info!("gpu clocks: the helper process started (sp-audio-host --gpu-clocks)");
            }
            Err(why) => self.wait_after(&format!("could not be started: {why}"), Duration::ZERO),
        }
    }

    /// The helper is lost: it is ended, told and started again later.
    fn lose(&mut self, loss: Loss) {
        let Some(link) = self.link.take() else {
            return;
        };
        let ran = link.started.elapsed();
        let mut process = link.process;
        // On a loss of its own it is ending: its exit code is worth a wait.
        let own = match loss {
            Loss::Gone => wait_exit(process.as_mut(), Instant::now() + GONE_WAIT),
            _ => None,
        };
        let ended = own.is_some() || self.kill(process);
        let why = match (&loss, own) {
            (_, Some(exit)) => format!("ended: {}", exit.code),
            (Loss::Gone, None) => "closed its output and was killed".to_string(),
            (Loss::Hung(age), None) => format!(
                "was killed: an NVML call has not returned for {} s",
                age.as_secs()
            ),
            (Loss::Rubbish(said), None) => format!("was killed: it said no status but {said}"),
        };
        let why = if ended {
            why
        } else {
            format!("{why} (it is not gone yet)")
        };
        self.wait_after(&why, ran);
        if let Loss::Hung(_) = loss {
            self.store.set_hung(Some(helper_error(&why)));
        }
    }

    /// Tells that there is no helper, for `why`, and when the next one comes.
    fn wait_after(&mut self, why: &str, ran: Duration) {
        let wait = self.backoff.lost(Instant::now(), ran);
        warn!(
            why,
            ran_s = ran.as_secs(),
            restart_in_s = wait.as_secs(),
            clocks_may_be_fixed = self.owed,
            "gpu clocks: the helper process is lost - playback goes on without it"
        );
        let state = if self.enabled {
            GpuClocksState::Refused
        } else {
            GpuClocksState::Off
        };
        self.store.set_hung(None);
        self.say(state, Some(helper_error(why)));
    }

    /// Closes the helper's stdin and waits, at most [`EXIT_WAIT`], until it
    /// freed the clocks and ended.
    fn end(&mut self) {
        let Some(link) = self.link.take() else {
            return;
        };
        let deadline = Instant::now() + EXIT_WAIT;
        drop(link.input);
        let left = || deadline.saturating_duration_since(Instant::now());
        while let Ok(Ok(reply)) = link.replies.recv_timeout(left()) {
            self.take(reply);
        }
        let mut process = link.process;
        match wait_exit(process.as_mut(), deadline) {
            Some(exit) if exit.clean => info!("gpu clocks: the helper process ended"),
            Some(exit) => warn!(
                code = exit.code,
                "gpu clocks: the helper process ended badly while it freed the clocks"
            ),
            None => {
                self.kill(process);
                warn!("gpu clocks: the helper process did not end in time - killed");
            }
        }
    }

    /// Kills `process`; whether it is gone (else it is `dying`).
    fn kill(&mut self, mut process: Box<dyn Process>) -> bool {
        process.kill();
        let gone = wait_exit(process.as_mut(), Instant::now() + GONE_WAIT).is_some();
        if !gone {
            self.dying = Some(process);
        }
        gone
    }

    /// Whether no killed helper is left.
    fn last_is_gone(&mut self) -> bool {
        if self.dying.as_mut().is_some_and(|p| p.exited().is_some()) {
            self.dying = None;
        }
        self.dying.is_none()
    }

    /// Publishes a status of SongPlayer's own: no helper says one.
    fn say(&self, state: GpuClocksState, error: Option<String>) {
        let before = self.store.current();
        let since = before.since_ms.filter(|_| before.state == state);
        self.store.publish(GpuClocksStatus {
            enabled: self.enabled,
            state,
            since_ms: Some(since.unwrap_or_else(now_ms)),
            error,
            ..GpuClocksStatus::default()
        });
    }
}

fn helper_error(why: &str) -> String {
    format!("the GPU clock helper {why}")
}

/// How `process` ended, waiting for it until `deadline`.
fn wait_exit(process: &mut dyn Process, deadline: Instant) -> Option<Exit> {
    while !deadline.saturating_duration_since(Instant::now()).is_zero() {
        let exit = process.exited();
        if exit.is_some() {
            return exit;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    process.exited()
}

/// Reads the helper's lines until it ends, SongPlayer lets it go, or a line
/// is no reply (the last thing said).
fn read_replies(output: impl Read, say: &Sender<Result<Reply, String>>) {
    let mut output = BufReader::new(output);
    loop {
        let mut line = Vec::new();
        match output.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let reply = serde_json::from_slice(&line).map_err(|_| {
            let said: String = String::from_utf8_lossy(&line).chars().take(80).collect();
            format!("{said:?}")
        });
        let rubbish = reply.is_err();
        if say.send(reply).is_err() || rubbish {
            return;
        }
    }
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
