//! #317: the GPU clock helper process: the only process that loads NVIDIA's
//! `nvml.dll`. It is `sp-audio-host.exe --gpu-clocks`, started by SongPlayer
//! (`link.rs`), and runs the hold (`worker.rs`): one step per line of its
//! stdin, one line of its stdout per step (`wire.rs`).
//!
//! It ends when its stdin does, whether SongPlayer closed it or was killed:
//! the clocks are freed first. That is why it is in no kill-on-close job. A
//! driver call that hangs then cannot keep it alive: [`EXIT_WAIT`] after the
//! end of its stdin it ends itself. It starts no process and writes no log:
//! SongPlayer logs what it says.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Instant;

use super::card::Opened;
use super::wire::Reply;
use super::worker::{Event, Inputs, Worker};
use super::{EXIT_WAIT, now_ms};

/// The exit code of a helper that a driver call kept from freeing the clocks.
pub const STUCK_EXIT: i32 = 3;

/// The helper process; its exit code.
#[cfg_attr(test, mutants::skip)] // the process entry; `serve` is tested
pub fn run(owed: bool) -> i32 {
    no_crash_dialog();
    serve(
        std::io::stdin(),
        std::io::stdout(),
        owed,
        open_card,
        end_now,
    )
}

/// Serves `input` until it ends, then frees the clocks; the exit code.
/// `owed`: the clocks may be fixed already and are this helper's to free.
/// `stuck` ends the process: called when freeing them takes longer than
/// [`EXIT_WAIT`].
pub fn serve(
    input: impl Read + Send + 'static,
    mut output: impl Write,
    owed: bool,
    open: impl FnMut() -> Opened,
    stuck: impl FnOnce() + Send + 'static,
) -> i32 {
    let (ask, asked) = channel::<Inputs>();
    let (freed, ended) = channel::<()>();
    // The step below may be stuck in a driver call when the input ends, so
    // the input has a thread of its own.
    std::thread::spawn(move || {
        for line in BufReader::new(input).lines() {
            let inputs = line.ok().and_then(|l| serde_json::from_str(&l).ok());
            let Some(inputs) = inputs else { break };
            if ask.send(inputs).is_err() {
                return;
            }
        }
        drop(ask);
        if ended.recv_timeout(EXIT_WAIT) == Err(RecvTimeoutError::Timeout) {
            stuck();
        }
    });
    let mut worker = Worker::new(open);
    if owed {
        worker.owe();
    }
    while let Ok(first) = asked.recv() {
        // After a slow step only the newest inputs count.
        let inputs = asked.try_iter().last().unwrap_or(first);
        let events = worker.step(Instant::now(), now_ms(), inputs);
        if answer(&mut output, &worker, events).is_err() {
            break; // SongPlayer is gone.
        }
    }
    let events = worker.stop(Instant::now(), now_ms());
    // Nobody may be left to read it.
    let _ = answer(&mut output, &worker, events);
    drop(worker);
    drop(freed);
    0
}

fn answer<O: FnMut() -> Opened>(
    output: &mut impl Write,
    worker: &Worker<O>,
    events: Vec<Event>,
) -> std::io::Result<()> {
    let reply = Reply {
        status: worker.status().clone(),
        owed: worker.owed(),
        events,
    };
    let mut line = serde_json::to_vec(&reply)?;
    line.push(b'\n');
    output.write_all(&line)?;
    output.flush()
}

/// A driver that ends this process opens no dialog on the wall.
#[cfg_attr(test, mutants::skip)] // platform wiring
pub(crate) fn no_crash_dialog() {
    #[cfg(windows)]
    super::win::no_crash_dialog();
}

/// Ends this process at once, whatever its other thread is stuck in.
#[cfg_attr(test, mutants::skip)] // platform wiring
pub(crate) fn end_now() {
    #[cfg(windows)]
    super::win::terminate(STUCK_EXIT as u32);
    #[cfg(not(windows))]
    std::process::exit(STUCK_EXIT);
}

/// The card the compositor runs on (Windows: `win.rs`).
#[cfg(windows)]
#[cfg_attr(test, mutants::skip)] // platform wiring
fn open_card() -> Opened {
    super::win::open()
}

/// Off Windows there is no card to hold.
#[cfg(not(windows))]
#[cfg_attr(test, mutants::skip)] // platform wiring
fn open_card() -> Opened {
    Opened::NoNvidia("not Windows: the clocks are held on Windows only".to_string())
}
