//! #414: the process that loads NVIDIA's `nvapi64.dll` for the wall check,
//! `sp-audio-host.exe --nvapi`, and SongPlayer's end of it. The driver may
//! end or hang a process that calls it (it does so to NVML's at a driver
//! reset, #317): then this helper is lost and the check says why, while
//! SongPlayer plays on.
//!
//! One line on its stdin asks, one JSON line of its stdout answers
//! ([`NvidiaFacts`]). SongPlayer starts it the first time the check needs
//! NVAPI and keeps it, so the DLL is loaded once. It ends when its stdin
//! does, SongPlayer closed or killed, within [`EXIT_WAIT`] even when the
//! driver holds it.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use tracing::{info, warn};

use super::nvapi::SET_UP_RETRY;
use super::read::NvidiaFacts;
use crate::playback::gpu_clocks::EXIT_WAIT;
use crate::playback::gpu_clocks::link::{Process, Started};

/// The argument that starts this helper instead of the audio host.
pub const HELPER_ARG: &str = "--nvapi";

/// How long an answer may take: under the wall check's own bound.
const ANSWER_WAIT: Duration = Duration::from_secs(5);

/// The longest line an answer may be, bytes.
const MAX_LINE: u64 = 65_536;

/// The helper process; its exit code.
#[cfg_attr(test, mutants::skip)] // the process entry; `serve` is tested
pub fn run() -> i32 {
    use crate::playback::gpu_clocks::helper;
    helper::no_crash_dialog();
    #[cfg(windows)]
    let read = {
        let mut session = super::nvapi::Session::unloaded();
        move || super::read::nvidia_facts(super::nvapi_win::read(&mut session))
    };
    #[cfg(not(windows))]
    let read = || NvidiaFacts::NoDriver;
    serve(
        std::io::stdin(),
        std::io::stdout(),
        read,
        EXIT_WAIT,
        helper::end_now,
    )
}

/// Answers each line of `input` with what `read` says, until it ends; the
/// exit code. `stuck` ends the process: called when a read still runs
/// `exit_wait` after the end of `input`.
fn serve(
    input: impl Read + Send + 'static,
    mut output: impl Write,
    mut read: impl FnMut() -> NvidiaFacts,
    exit_wait: Duration,
    stuck: impl FnOnce() + Send + 'static,
) -> i32 {
    let (ask, asked) = channel();
    let (done, ended) = channel::<()>();
    // The read below may be stuck in the driver when the input ends, so the
    // input has a thread of its own.
    std::thread::spawn(move || {
        for line in BufReader::new(input).lines() {
            if line.is_err() || ask.send(()).is_err() {
                break;
            }
        }
        drop(ask);
        if ended.recv_timeout(exit_wait) == Err(RecvTimeoutError::Timeout) {
            stuck();
        }
    });
    while asked.recv().is_ok() {
        let mut line = serde_json::to_vec(&read()).unwrap_or_default();
        line.push(b'\n');
        if output
            .write_all(&line)
            .and_then(|()| output.flush())
            .is_err()
        {
            break; // SongPlayer is gone.
        }
    }
    drop(done);
    0
}

/// The running helper.
struct Link {
    input: Box<dyn Write + Send>,
    answers: Receiver<Result<NvidiaFacts, String>>,
    process: Box<dyn Process + Send>,
}

/// SongPlayer's end: starts the helper with `launch` and asks it.
struct Client<L> {
    launch: L,
    answer_wait: Duration,
    /// How long after a loss its reason is the answer.
    retry: Duration,
    link: Option<Link>,
    lost: Option<(Instant, String)>,
    /// A killed helper that may not be gone yet: no second one beside it.
    dying: Option<Box<dyn Process + Send>>,
}

impl<L: FnMut() -> Result<Started, String>> Client<L> {
    const fn new(launch: L, answer_wait: Duration, retry: Duration) -> Self {
        Self {
            launch,
            answer_wait,
            retry,
            link: None,
            lost: None,
            dying: None,
        }
    }

    /// What NVAPI says now; a lost helper's reason instead of both reads.
    fn ask(&mut self) -> NvidiaFacts {
        self.answer().unwrap_or_else(|why| NvidiaFacts::Read {
            connected: Err(why.clone()),
            grids: Err(why),
        })
    }

    fn answer(&mut self) -> Result<NvidiaFacts, String> {
        if let Some((at, why)) = &self.lost
            && self.retry.checked_sub(at.elapsed()).is_some()
        {
            return Err(why.clone());
        }
        if let Some(last) = self.dying.as_mut()
            && last.exited().is_none()
        {
            return Err("the last NVAPI helper is not gone yet".to_string());
        }
        let mut link = match self.link.take() {
            Some(link) => link,
            None => self.start().map_err(|why| self.lose(why))?,
        };
        // A failed write = it ended: its output says so at once.
        let _ = link.input.write_all(b"\n");
        let why = match link.answers.recv_timeout(self.answer_wait) {
            Ok(Ok(facts)) => {
                self.link = Some(link);
                return Ok(facts);
            }
            Ok(Err(said)) => format!("the NVAPI helper said no answer but {said}"),
            Err(RecvTimeoutError::Disconnected) => match link.process.exited() {
                Some(exit) => format!("the NVAPI helper ended: {}", exit.code),
                None => "the NVAPI helper closed its output".to_string(),
            },
            Err(RecvTimeoutError::Timeout) => {
                format!("NVAPI did not answer within {:?}", self.answer_wait)
            }
        };
        link.process.kill();
        self.dying = Some(link.process);
        Err(self.lose(why))
    }

    fn start(&mut self) -> Result<Link, String> {
        let started = (self.launch)()?;
        let (say, answers) = channel();
        let output = started.output;
        std::thread::Builder::new()
            .name("nvapi-read".to_string())
            .spawn(move || {
                let mut output = BufReader::new(output);
                while let Some(answer) = next_answer(&mut output) {
                    if say.send(answer).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| format!("the NVAPI helper's reader did not start: {e}"))?;
        info!("wall: the NVAPI helper process started (sp-audio-host --nvapi)");
        Ok(Link {
            input: started.input,
            answers,
            process: started.process,
        })
    }

    fn lose(&mut self, why: String) -> String {
        warn!(why, "wall: the NVAPI helper is lost");
        self.lost = Some((Instant::now(), why.clone()));
        why
    }
}

/// The next line as an answer; `None` = the output ended.
fn next_answer(output: &mut impl BufRead) -> Option<Result<NvidiaFacts, String>> {
    let mut line = String::new();
    match output.by_ref().take(MAX_LINE).read_line(&mut line) {
        Ok(0) => None,
        Ok(_) => Some(serde_json::from_str(&line).map_err(|e| format!("{line:?} ({e})"))),
        Err(e) => Some(Err(e.to_string())),
    }
}

/// Starts the helper next to SongPlayer's exe.
#[cfg_attr(test, mutants::skip)] // platform wiring
fn launch() -> Result<Started, String> {
    crate::playback::gpu_clocks::start_host(&[HELPER_ARG])
}

/// Asks the process's one helper.
#[cfg_attr(test, mutants::skip)] // platform wiring; `Client` is tested
pub fn ask() -> NvidiaFacts {
    type Launch = fn() -> Result<Started, String>;
    static CLIENT: Mutex<Client<Launch>> =
        Mutex::new(Client::new(launch, ANSWER_WAIT, SET_UP_RETRY));
    CLIENT.lock().unwrap_or_else(PoisonError::into_inner).ask()
}

#[cfg(test)]
#[path = "nvapi_helper_tests.rs"]
mod tests;
