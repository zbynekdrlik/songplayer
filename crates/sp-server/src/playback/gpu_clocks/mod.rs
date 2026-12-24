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
//! 12 W while it holds.
//!
//! **How**: NVIDIA's NVML, what `nvidia-smi -lgc` / `-lmc` call
//! (`nvml.rs`: the interface and its source; `win.rs`: the calls, Windows
//! only), **in a process of its own, never in SongPlayer's**: on 22.12.2026
//! the display driver reset, `nvml.dll` faulted (0xc0000005) and took
//! SongPlayer down in the middle of playback; `nvidia-smi.exe` crashed at
//! the same offset. So the hold (`worker.rs`) runs in the helper
//! (`helper.rs`: `sp-audio-host.exe --gpu-clocks`, the exe the installer and
//! both deploys already know). SongPlayer's thread `gpu-clocks` (`link.rs`)
//! tells it once a second ([`STEP_EVERY`]) what plays
//! (`NdiHealthRegistry::any_decoding`, a heartbeat ≤ 5 s old) and the switch,
//! which a task reads every [`SETTINGS_POLL`], and publishes and logs what it
//! answers (`wire.rs`: JSON lines over its stdin and stdout). Nothing in
//! playback waits for it.
//!
//! The helper runs only while the switch is on, or until it freed what is
//! fixed. It frees the clocks and ends when its stdin closes, so also when
//! SongPlayer is killed. A helper that dies, does not answer for
//! `hold::HUNG_AFTER` (10 s), says rubbish or cannot be started is one WARN
//! and the status' `error`; the next one starts 5 s later, then 10, 20 … up
//! to 1 h, and takes the clocks over.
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
use std::sync::{Arc, LazyLock, PoisonError, RwLock};
use std::time::Duration;

use sp_core::gpu_clocks::{
    DEFAULT_GPU_CLOCKS_HOLD, GpuClocksStatus, SETTING_GPU_CLOCKS_HOLD, gpu_clocks_hold,
};
use sqlx::SqlitePool;
use tokio::sync::{broadcast, oneshot};
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::audio_host::launch::{host_exe_beside, missing_exe};
use crate::playback::ndi_health::NdiHealthRegistry;

pub mod card;
pub mod choice;
pub mod helper;
pub mod hold;
pub mod link;
pub mod nvml;
pub mod wire;
pub mod worker;

use hold::HUNG_AFTER;
use link::{RESTART_FIRST, Started, Supervisor};
use worker::{Event, FreeWhy, Inputs};

/// How often the hold takes a step.
pub const STEP_EVERY: Duration = Duration::from_secs(1);

/// How often the switch is re-read (the cadence of the other settings
/// tasks).
pub const SETTINGS_POLL: Duration = Duration::from_secs(5);

/// How long the app's exit waits for the clocks to be freed.
pub const EXIT_WAIT: Duration = Duration::from_secs(3);

/// The published status (one per process: [`global`]; a test makes its own):
/// the `gpu-clocks` thread writes what the helper says, and whether the last
/// helper was stuck in a driver call.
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

    /// Why the helper was stuck in a driver call, until one answers again.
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

    /// Why the helper was stuck, or `None` once one answers again.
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
struct Parts<L, P> {
    /// Starts a helper; told whether the clocks may be fixed already.
    launch: L,
    /// Whether any pipeline plays.
    playing: P,
    store: &'static GpuClocksStore,
    step_every: Duration,
    settings_every: Duration,
    /// How long the helper may take for an answer before it counts as hung.
    hung_after: Duration,
    /// How long after the first loss of a helper the next one starts.
    restart_first: Duration,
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
        launch: launch_helper,
        playing: move || registry.any_decoding(),
        store: global(),
        step_every: STEP_EVERY,
        settings_every: SETTINGS_POLL,
        hung_after: HUNG_AFTER,
        restart_first: RESTART_FIRST,
    };
    tokio::spawn(run(pool.clone(), parts, shutdown.subscribe()))
}

/// Starts the helper next to SongPlayer's exe.
#[cfg_attr(test, mutants::skip)] // platform wiring; `link::start` is tested
fn launch_helper(owed: bool) -> Result<Started, String> {
    start_host(&wire::helper_args(owed))
}

/// Starts a helper of its own, `sp-audio-host.exe` with `args`, next to
/// SongPlayer's exe (#414: the wall check's NVAPI helper too).
#[cfg_attr(test, mutants::skip)] // platform wiring; `link::start` is tested
pub(crate) fn start_host(args: &[&str]) -> Result<Started, String> {
    let exe = std::env::current_exe().map_err(|e| format!("SongPlayer's own exe path: {e}"))?;
    let host = host_exe_beside(&exe);
    if !host.is_file() {
        return Err(missing_exe(&host));
    }
    let mut command = std::process::Command::new(host);
    command.args(args);
    link::start(command)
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

/// Runs the `gpu-clocks` thread and follows the switch until the shutdown,
/// then waits until the thread's helper freed the clocks.
async fn run<L, P>(pool: SqlitePool, parts: Parts<L, P>, mut shutdown: broadcast::Receiver<()>)
where
    L: FnMut(bool) -> Result<Started, String> + Send + 'static,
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
/// then the helper frees the clocks and ends.
fn hold_until<L, P>(stopped: &Receiver<()>, parts: Parts<L, P>, enabled: &AtomicBool)
where
    L: FnMut(bool) -> Result<Started, String>,
    P: Fn() -> bool,
{
    let mut helper = Supervisor::new(
        parts.launch,
        parts.store,
        parts.hung_after,
        parts.restart_first,
    );
    loop {
        helper.step(Inputs {
            enabled: enabled.load(Ordering::Relaxed),
            playing: (parts.playing)(),
        });
        if stopped.recv_timeout(parts.step_every) != Err(RecvTimeoutError::Timeout) {
            break;
        }
    }
    helper.finish();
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

/// The helper as a real process (Linux: signals, a card in a directory).
// Two attributes: cargo-mutants knows a test module by a plain `cfg(test)`.
#[cfg(test)]
#[cfg(target_os = "linux")]
mod process_tests;
