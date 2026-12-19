//! #317: SongPlayer holds the NVIDIA GPU's clocks fixed while it plays video.
//!
//! **Why** (measured A/B/A/B on resolume-snv, 19.12.2026, #317): the end of
//! a 3840×2160 hardware decode makes the NVIDIA driver set the GPU's clocks
//! anew 2.2–3.0 s later, and the whole GPU stands still for 40–190 ms:
//! Arena, `SP-program-MAX` and the wall with it. With the clocks free 16 of
//! 16 such ends stalled, with both fixed none did. The memory clock alone
//! does not help (6 of 6 still stalled), nor a range of graphics clocks.
//!
//! **What**: from the first playlist pipeline that plays, on program or
//! off, both clocks are fixed (`choice.rs`: the highest memory clock, the
//! graphics clock nearest to 85 % of the maximum), and given back to the
//! driver ten minutes after the last one stopped, when the switch
//! `gpu_clocks_hold` goes off and at a clean exit (`hold.rs`). It costs some
//! 12 W while it holds. A killed process leaves them fixed until the next
//! start, whose own hold takes them over, or a reboot.
//!
//! **How**: NVIDIA's NVML, what `nvidia-smi -lgc` / `-lmc` call
//! (`nvml.rs`: the interface and its source; `win.rs`: the calls, Windows
//! only). NVML calls block, so they run on one thread of their own
//! (`gpu-clocks`), one step a second ([`STEP_EVERY`]) over what plays
//! (`NdiHealthRegistry::any_decoding`, a heartbeat ≤ 5 s old) and over the
//! switch, which a task reads every [`SETTINGS_POLL`]. Nothing in playback
//! waits for it: a driver call that hangs stops only this thread.
//!
//! **A card that refuses** (no NVIDIA, no driver, no right, a laptop with
//! no memory lock) runs as without this: one WARN, the state says why
//! (`GET /api/v1/status` `gpu_clocks`), asked again after 1 min doubling to
//! 1 h.
//!
//! **Another program that frees the clocks** (`nvidia-smi -rgc` by hand):
//! NVML cannot read a locked range back, so the CURRENT clocks are read
//! every 10 s and, after three reads in a row more than 45 MHz off the set
//! ones, set again, at most once a minute, with one WARN. What that cannot
//! see: freed clocks that happen to run within 45 MHz of the set ones (the
//! card's load decides); and a card that throttles below them (heat, power)
//! reads the same as a freed one: it is then set again once a minute, which
//! changes nothing for it, and the one WARN names both.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use sp_core::gpu_clocks::{
    DEFAULT_GPU_CLOCKS_HOLD, GpuClocksStatus, SETTING_GPU_CLOCKS_HOLD, gpu_clocks_hold,
};
use sqlx::SqlitePool;
use tokio::sync::{broadcast, oneshot};
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::playback::ndi_health::NdiHealthRegistry;

pub mod card;
pub mod choice;
pub mod hold;
pub mod nvml;
pub mod worker;

use card::Opened;
use worker::{Event, FreeWhy, Inputs, Worker};

/// How often the hold takes a step.
pub const STEP_EVERY: Duration = Duration::from_secs(1);

/// How often the switch is re-read (the cadence of the other settings
/// tasks).
pub const SETTINGS_POLL: Duration = Duration::from_secs(5);

/// How long the app's exit waits for the clocks to be freed.
pub const EXIT_WAIT: Duration = Duration::from_secs(3);

/// The published status (one per process: [`global`]; a test makes its own).
#[derive(Debug, Default)]
pub struct GpuClocksStore(RwLock<GpuClocksStatus>);

impl GpuClocksStore {
    /// The status now (a copy: no lock is held after the call).
    pub fn current(&self) -> GpuClocksStatus {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces the status.
    pub(crate) fn publish(&self, status: GpuClocksStatus) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = status;
    }
}

/// The process's status, read by `GET /api/v1/status`.
pub fn global() -> &'static GpuClocksStore {
    static STORE: LazyLock<GpuClocksStore> = LazyLock::new(GpuClocksStore::default);
    &STORE
}

/// What the hold runs on: the box's ([`start`]) or a test's own.
struct Parts<O, P> {
    /// Looks for the card (on the hold's thread).
    open: O,
    /// Whether any pipeline plays.
    playing: P,
    store: &'static GpuClocksStore,
    step_every: Duration,
    settings_every: Duration,
}

/// Holds the clocks from now until the shutdown, over the box's card and
/// `registry`'s pipelines; the task ends once the clocks are freed
/// (`exit_wait::wait_ended`).
#[cfg_attr(test, mutants::skip)] // platform wiring; `run` is tested over a fake card
pub fn start(
    pool: &SqlitePool,
    registry: &Arc<NdiHealthRegistry>,
    shutdown: &broadcast::Sender<()>,
) -> JoinHandle<()> {
    let registry = registry.clone();
    let parts = Parts {
        open: open_card,
        playing: move || registry.any_decoding(),
        store: global(),
        step_every: STEP_EVERY,
        settings_every: SETTINGS_POLL,
    };
    tokio::spawn(run(pool.clone(), parts, shutdown.subscribe()))
}

/// The card the compositor runs on (Windows: `win.rs`).
#[cfg(windows)]
#[cfg_attr(test, mutants::skip)] // platform wiring
fn open_card() -> Opened {
    win::open()
}

/// Off Windows there is no card to hold.
#[cfg(not(windows))]
#[cfg_attr(test, mutants::skip)] // platform wiring
fn open_card() -> Opened {
    Opened::NoNvidia("not Windows: the clocks are held on Windows only".to_string())
}

/// The switch as stored; `current` when it cannot be read (WARN).
async fn read_switch(pool: &SqlitePool, current: bool) -> bool {
    match crate::db::models::get_setting(pool, SETTING_GPU_CLOCKS_HOLD).await {
        Ok(raw) => gpu_clocks_hold(raw.as_deref()),
        Err(e) => {
            warn!(%e, "gpu clocks: reading {SETTING_GPU_CLOCKS_HOLD} failed - it stays as it was");
            current
        }
    }
}

/// Runs the hold's thread and follows the switch until the shutdown, then
/// waits until the thread freed the clocks.
async fn run<O, P>(pool: SqlitePool, parts: Parts<O, P>, mut shutdown: broadcast::Receiver<()>)
where
    O: FnMut() -> Opened + Send + 'static,
    P: Fn() -> bool + Send + 'static,
{
    let enabled = Arc::new(AtomicBool::new(
        read_switch(&pool, DEFAULT_GPU_CLOCKS_HOLD).await,
    ));
    let settings_every = parts.settings_every;
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let (freed, ended) = oneshot::channel::<()>();
    let switch = enabled.clone();
    let spawned = std::thread::Builder::new()
        .name("gpu-clocks".to_string())
        .spawn(move || {
            hold_until(&stopped, parts, &switch);
            let _ = freed.send(());
        });
    if let Err(e) = spawned {
        warn!(%e, "gpu clocks: the thread did not start - the clocks are not held");
        return;
    }
    loop {
        tokio::select! {
            _ = shutdown.recv() => break,
            _ = tokio::time::sleep(settings_every) => {
                let on = read_switch(&pool, enabled.load(Ordering::Relaxed)).await;
                enabled.store(on, Ordering::Relaxed);
            }
        }
    }
    drop(stop);
    // An error = the thread is gone without a word (a panic): ended too.
    let _ = ended.await;
}

/// The thread: a step every `step_every` until `stopped`'s sender is gone,
/// then the clocks are freed.
fn hold_until<O: FnMut() -> Opened, P: Fn() -> bool>(
    stopped: &Receiver<()>,
    parts: Parts<O, P>,
    enabled: &AtomicBool,
) {
    let mut worker = Worker::new(parts.open);
    let tell = |worker: &Worker<O>, events: Vec<Event>| {
        parts.store.publish(worker.status().clone());
        events.iter().for_each(log);
    };
    loop {
        let inputs = Inputs {
            enabled: enabled.load(Ordering::Relaxed),
            playing: (parts.playing)(),
        };
        let events = worker.step(Instant::now(), now_ms(), inputs);
        tell(&worker, events);
        if stopped.recv_timeout(parts.step_every) != Err(RecvTimeoutError::Timeout) {
            break;
        }
    }
    let events = worker.stop(Instant::now(), now_ms());
    tell(&worker, events);
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The log line of an event.
#[cfg_attr(test, mutants::skip)] // log text only; the events are pinned by `worker`'s tests
fn log(event: &Event) {
    match event {
        Event::Held {
            card,
            graphics_mhz,
            memory_mhz,
        } => info!(
            card,
            graphics_mhz,
            memory_mhz,
            "gpu clocks: held while video plays (a 4K song's end no longer stops the GPU)"
        ),
        Event::HeldPartly {
            card,
            graphics_mhz,
            why,
        } => warn!(
            card,
            graphics_mhz,
            why,
            "gpu clocks: only the graphics clock is held - the card refused the memory clock"
        ),
        Event::Refused { why } => warn!(
            why,
            "gpu clocks: not held - the card refused; asked again later, ever less often"
        ),
        Event::NoNvidia { why } => {
            warn!(why, "gpu clocks: not held - no NVIDIA card on this PC")
        }
        Event::Freed { why, held } => info!(
            graphics_mhz = held.graphics,
            memory_mhz = held.memory,
            "gpu clocks: freed - {}",
            match why {
                FreeWhy::Idle => "nothing has played for ten minutes",
                FreeWhy::SwitchedOff => "the switch gpu_clocks_hold is off",
                FreeWhy::Exit => "SongPlayer ends",
            }
        ),
        Event::FreeFailed { why } => warn!(
            why,
            "gpu clocks: could not be freed - tried again later, ever less often"
        ),
        Event::Moved { set, read } => warn!(
            graphics_mhz = set.graphics,
            memory_mhz = set.memory,
            read,
            "gpu clocks: no longer the held ones (another program freed them, or the card \
             throttles) - set again, at most once a minute"
        ),
    }
}

#[cfg(windows)]
#[path = "win.rs"]
mod win;

#[cfg(test)]
mod fake;

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
