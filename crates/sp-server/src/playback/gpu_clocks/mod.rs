//! #317: SongPlayer holds the NVIDIA GPU's clocks fixed while it plays video.
//!
//! **Why** (measured A/B/A/B on resolume-snv, 19.12.2026, #317): the end of
//! a 3840×2160 hardware decode makes the NVIDIA driver set the GPU's clocks
//! anew 2.2–3.0 s later, and the whole GPU stands still for 40–190 ms:
//! Arena, `SP-program-MAX` and the wall with it. With the clocks free 16 of
//! 16 such ends stalled, with both fixed none did. The memory clock alone
//! does not help (6 of 6 still stalled), nor a range of graphics clocks.
//!
//! **Where**: only where the setting `gpu_clocks_hold` is exactly `true`
//! (off by default): stored on resolume-snv, where the stall and the hold
//! were measured; resolume-pp (a notebook card, boost 1035–1485 MHz) is
//! measured at its next power-on first.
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
//! waits for it: a driver call that hangs stops only this thread, and the
//! settings task sees it: a step older than `hold::HUNG_AFTER` (10 s) is one
//! WARN and the status' `error` until the thread steps again.
//!
//! **A card that refuses** (no NVIDIA, no driver, no right, a laptop with
//! no memory lock) runs as without this: one WARN, the state says why
//! (`GET /api/v1/status` `gpu_clocks`), asked again after 1 min doubling to
//! 1 h.
//!
//! **Another program that frees the clocks** (`nvidia-smi -rgc` by hand):
//! NVML cannot read a locked range back, so the CURRENT clocks are read
//! every 10 s (a card that cannot say them is asked no more often); three
//! reads in a row more than 45 MHz off the set ones show `moved`, and the
//! clocks are set again 1 min after they were set, then 2, 4 … up to 1 h
//! after each re-apply, with one WARN; only 10 min on the set clocks start
//! the wait over and make a new move news. A card that THROTTLES (the
//! graphics clock under the set one, and NVML's clocks event reasons name a
//! power cap, a slowdown, heat or a power brake) is no freed lock: it shows
//! `throttled`, one WARN, and is left alone. The status carries the clocks
//! the card really runs at. What this cannot see: freed clocks that happen
//! to run within 45 MHz of the set ones (the card's load decides), and a
//! throttle on a driver that names no reason (read as freed: set again ever
//! less often, which changes nothing for it).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, RwLock};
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
use hold::{HUNG_AFTER, Stall, StallWatch};
use worker::{Event, FreeWhy, Inputs, Worker};

/// How often the hold takes a step.
pub const STEP_EVERY: Duration = Duration::from_secs(1);

/// How often the switch is re-read (the cadence of the other settings
/// tasks).
pub const SETTINGS_POLL: Duration = Duration::from_secs(5);

/// How long the app's exit waits for the clocks to be freed.
pub const EXIT_WAIT: Duration = Duration::from_secs(3);

/// The published status (one per process: [`global`]; a test makes its own):
/// the hold's thread writes the status, the settings task whether that
/// thread is stuck in a driver call.
#[derive(Debug, Default)]
pub struct GpuClocksStore {
    status: RwLock<GpuClocksStatus>,
    hung: RwLock<Option<String>>,
}

impl GpuClocksStore {
    /// The status now (a copy: no lock is held after the call); a hung
    /// driver call is its error.
    pub fn current(&self) -> GpuClocksStatus {
        let mut status = self
            .status
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let hung = self.hung.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(why) = hung.as_ref() {
            status.error = Some(why.clone());
        }
        status
    }

    /// Why the hold's thread is stuck in a driver call, if it is.
    pub fn hung(&self) -> Option<String> {
        self.hung
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces the status.
    pub(crate) fn publish(&self, status: GpuClocksStatus) {
        *self.status.write().unwrap_or_else(PoisonError::into_inner) = status;
    }

    /// Why the hold's thread is stuck, or `None` once it steps again.
    pub(crate) fn set_hung(&self, why: Option<String>) {
        *self.hung.write().unwrap_or_else(PoisonError::into_inner) = why;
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
    /// How long one step may take before it counts as hung.
    hung_after: Duration,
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
        hung_after: HUNG_AFTER,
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

/// Runs the hold's thread and follows the switch (and whether the thread is
/// stuck in a driver call) until the shutdown, then waits until the thread
/// freed the clocks.
async fn run<O, P>(pool: SqlitePool, parts: Parts<O, P>, mut shutdown: broadcast::Receiver<()>)
where
    O: FnMut() -> Opened + Send + 'static,
    P: Fn() -> bool + Send + 'static,
{
    let enabled = Arc::new(AtomicBool::new(
        read_switch(&pool, DEFAULT_GPU_CLOCKS_HOLD).await,
    ));
    let (settings_every, hung_after, store) = (parts.settings_every, parts.hung_after, parts.store);
    let stepped = Arc::new(Mutex::new(Instant::now()));
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let (freed, ended) = oneshot::channel::<()>();
    let (switch, stamp) = (enabled.clone(), stepped.clone());
    let spawned = std::thread::Builder::new()
        .name("gpu-clocks".to_string())
        .spawn(move || {
            hold_until(&stopped, parts, &switch, &stamp);
            let _ = freed.send(());
        });
    if let Err(e) = spawned {
        warn!(%e, "gpu clocks: the thread did not start - the clocks are not held");
        return;
    }
    let mut stall = StallWatch::default();
    loop {
        tokio::select! {
            _ = shutdown.recv() => break,
            _ = tokio::time::sleep(settings_every) => {
                let on = read_switch(&pool, enabled.load(Ordering::Relaxed)).await;
                enabled.store(on, Ordering::Relaxed);
                let age = stepped.lock().unwrap_or_else(PoisonError::into_inner).elapsed();
                follow_stall(store, stall.check(age, hung_after), age);
            }
        }
    }
    drop(stop);
    // An error = the thread is gone without a word (a panic): ended too.
    let _ = ended.await;
    store.set_hung(None);
}

/// A stuck thread is the status' error while it lasts, one WARN when it
/// starts and one INFO when it ends.
fn follow_stall(store: &GpuClocksStore, stall: Stall, age: Duration) {
    match stall {
        Stall::Fine => {}
        Stall::Hung { tell } => {
            let secs = age.as_secs();
            store.set_hung(Some(format!(
                "an NVML call has not returned for {secs} s: the clocks are as it left them"
            )));
            if tell {
                warn!(
                    age_s = secs,
                    "gpu clocks: a driver call has not returned - the hold waits for it \
                     (playback does not)"
                );
            }
        }
        Stall::Back => {
            store.set_hung(None);
            info!("gpu clocks: the driver call returned - the hold steps again");
        }
    }
}

/// The thread: a step every `step_every` until `stopped`'s sender is gone,
/// then the clocks are freed; `stepped` is when its last step ended.
fn hold_until<O: FnMut() -> Opened, P: Fn() -> bool>(
    stopped: &Receiver<()>,
    parts: Parts<O, P>,
    enabled: &AtomicBool,
    stepped: &Mutex<Instant>,
) {
    let mut worker = Worker::new(parts.open);
    let tell = |worker: &Worker<O>, events: Vec<Event>| {
        parts.store.publish(worker.status().clone());
        *stepped.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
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
            "gpu clocks: no longer the held ones (another program freed them?) - set again, \
             then each time a while later (1 min doubling to 1 h)"
        ),
        Event::Throttled { set, read, reasons } => warn!(
            graphics_mhz = set.graphics,
            memory_mhz = set.memory,
            read,
            reasons,
            "gpu clocks: the card throttles under the held graphics clock - left alone"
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
