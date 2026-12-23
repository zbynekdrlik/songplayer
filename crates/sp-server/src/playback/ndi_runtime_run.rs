//! #357: the process's NDI handles and the `ndi-runtime` supervisor thread
//! (design comment 7857136813).
//!
//! [`open`] opens the NDI library once ([`NdiShared`]: the library, the
//! [`NdiLink`] every holder follows, and the supervisor's
//! [`RuntimeControl`]). [`spawn_supervisor`] starts the `ndi-runtime`
//! thread: its first step starts the process's first span at once, on
//! whatever addresses the PC has (#60's network-ready wait is deleted: the
//! address watch asks a re-init once a lease arrives), then one re-init per
//! request ([`RuntimeControl::request`]). Every step is
//! [`step::reinit`]: drain, wait for the old span's death, start, wait for
//! SP-program's port, publish.
//!
//! Requests come from the address watch (a later checklist line) and, for
//! the live A/B only, `POST /api/v1/program/ndi-reinit`. Several requests
//! before one is served are one re-init (the first reason is kept).

use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use sp_ndi::{NdiLib, NdiRuntime};
use tracing::{info, warn};

use super::link::NdiLink;
use super::step::{self, Step};

/// The supervisor's state, served by the route (and `ndi.runtime`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RuntimeStatus {
    /// `starting` (the first span), `running`, `reinit`, `stopped`.
    pub state: &'static str,
    /// The link's epoch at the last publish.
    pub epoch: u64,
    /// Re-inits served since the start (the first span not counted).
    pub reinits: u64,
    /// Why the last re-init ran.
    pub last_reason: Option<String>,
    /// How long the last re-init took, drain to publish.
    pub last_gap_ms: Option<u64>,
    /// Failed span starts since the start.
    pub start_failures: u64,
    /// The PC's IPv4 addresses read right before the current span started:
    /// what the runtime could bind.
    pub bound: Vec<Ipv4Addr>,
}

struct Control {
    requested: Option<String>,
    stopped: bool,
    status: RuntimeStatus,
}

/// The supervisor's requests, its sleep and its status (see the module doc).
pub struct RuntimeControl {
    inner: Mutex<Control>,
    wake: Condvar,
}

impl Default for RuntimeControl {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeControl {
    /// No request, not stopped, `starting`.
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Control {
                requested: None,
                stopped: false,
                status: RuntimeStatus {
                    state: "starting",
                    ..RuntimeStatus::default()
                },
            }),
            wake: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Control> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Ask for a re-init (`reason` names it); `false` once stopped. A
    /// request while one waits keeps the first reason.
    pub fn request(&self, reason: &str) -> bool {
        let mut c = self.lock();
        if c.stopped {
            return false;
        }
        if c.requested.is_none() {
            c.requested = Some(reason.to_string());
        }
        self.wake.notify_all();
        true
    }

    /// Block until a request (its reason) or the stop (`None`).
    pub fn wait_request(&self) -> Option<String> {
        let mut c = self.lock();
        loop {
            if c.stopped {
                return None;
            }
            if let Some(reason) = c.requested.take() {
                return Some(reason);
            }
            c = self.wake.wait(c).unwrap_or_else(|p| p.into_inner());
        }
    }

    /// Sleep `d` (woken early only by the stop); `false` once stopped.
    pub fn sleep(&self, d: Duration) -> bool {
        let c = self.lock();
        if c.stopped {
            return false;
        }
        let (c, _) = self
            .wake
            .wait_timeout_while(c, d, |c| !c.stopped)
            .unwrap_or_else(|p| p.into_inner());
        !c.stopped
    }

    /// The process ends: every wait returns, no request is taken.
    pub fn stop(&self) {
        self.lock().stopped = true;
        self.wake.notify_all();
    }

    /// The supervisor's state now.
    pub fn status(&self) -> RuntimeStatus {
        self.lock().status.clone()
    }

    pub(crate) fn update(&self, f: impl FnOnce(&mut RuntimeStatus)) {
        f(&mut self.lock().status);
    }
}

/// The supervisor's loop over `link` (generic so the tests drive it with a
/// fake span): the first step at once, then one per request, until the
/// stop. `read` gives the PC's addresses right before every start (the
/// span's `bound`: a list read later could name one the span never bound);
/// `start` makes a span; `ports_free` waits for SP-program's port;
/// `sleep(d)` waits inside a step (production: `control.sleep`).
pub fn supervise<R>(
    link: &NdiLink<R>,
    control: &RuntimeControl,
    mut read: impl FnMut() -> Option<BTreeSet<Ipv4Addr>>,
    mut start: impl FnMut() -> Result<Arc<R>, String>,
    mut ports_free: impl FnMut(),
    mut sleep: impl FnMut(Duration) -> bool,
) {
    let mut first = true;
    loop {
        let reason = if first {
            "start".to_string()
        } else {
            let Some(reason) = control.wait_request() else {
                break;
            };
            info!(reason = %reason, "ndi runtime: a re-init is requested (#357)");
            reason
        };
        control.update(|s| s.state = if first { "starting" } else { "reinit" });
        let began = Instant::now();
        let start_read = || {
            // An unreadable list counts as nothing bound: one re-init too
            // many, never one too few.
            let bound = read().unwrap_or_default();
            control.update(|s| s.bound = bound.into_iter().collect());
            start()
        };
        let outcome = step::reinit(link, start_read, &mut ports_free, &mut sleep);
        let Step::Published {
            epoch,
            start_failures,
            ..
        } = outcome
        else {
            break;
        };
        let gap_ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
        control.update(|s| {
            s.state = "running";
            s.epoch = epoch;
            s.start_failures += u64::from(start_failures);
            if !first {
                s.reinits += 1;
                s.last_gap_ms = Some(gap_ms);
                s.last_reason = Some(reason);
            }
        });
        first = false;
    }
    control.update(|s| s.state = "stopped");
    info!("ndi runtime: the supervisor stopped");
}

/// The process's NDI: the library (opened once, loaded for the process),
/// the span every holder follows, the supervisor's control.
#[allow(missing_debug_implementations)]
pub struct NdiShared {
    /// The span every holder of NDI objects follows.
    pub link: Arc<NdiLink<NdiRuntime>>,
    /// The supervisor's requests and status.
    pub control: RuntimeControl,
    lib: Arc<NdiLib>,
}

static INSTALLED: OnceLock<Arc<NdiShared>> = OnceLock::new();

/// Open the NDI library (no span yet: [`spawn_supervisor`] starts it);
/// `None` without the NDI runtime. The first one opened is the process's
/// ([`installed`], the route's way to the supervisor).
#[cfg_attr(test, mutants::skip)] // needs the NDI runtime (never on Linux CI)
pub fn open() -> Option<Arc<NdiShared>> {
    match NdiLib::open() {
        Ok(lib) => {
            info!("NDI library opened — the ndi-runtime supervisor starts its span (#357)");
            let shared = Arc::new(NdiShared {
                link: Arc::new(NdiLink::new()),
                control: RuntimeControl::new(),
                lib: Arc::new(lib),
            });
            let _ = INSTALLED.set(shared.clone());
            Some(shared)
        }
        Err(e) => {
            warn!(%e, "NDI SDK not available — no SP-program, no NDI input");
            None
        }
    }
}

/// The process's NDI, once [`open`]ed.
#[cfg_attr(test, mutants::skip)] // set only with the NDI runtime: `None` in every test
pub fn installed() -> Option<&'static Arc<NdiShared>> {
    INSTALLED.get()
}

/// Start the `ndi-runtime` thread over `shared` ([`supervise`] with the real
/// span and port wait).
#[cfg_attr(test, mutants::skip)] // needs the NDI runtime (never on Linux CI)
pub fn spawn_supervisor(shared: Arc<NdiShared>) {
    let spawned = std::thread::Builder::new()
        .name("ndi-runtime".into())
        .spawn(move || {
            let lib = shared.lib.clone();
            supervise(
                &shared.link,
                &shared.control,
                super::addresses::read_addresses,
                || NdiRuntime::start(lib.clone()).map_err(|e| e.to_string()),
                crate::playback::startup_pipelines::wait_for_program_ports_blocking,
                |d| shared.control.sleep(d),
            );
        });
    if let Err(e) = spawned {
        warn!(%e, "ndi runtime: spawning the supervisor failed — no NDI span (#357)");
    }
}

/// The process ends: the supervisor stops and every holder's open helper
/// waiting for a span returns.
#[cfg_attr(test, mutants::skip)] // two calls, each tested on its own
pub fn stop(shared: &NdiShared) {
    shared.control.stop();
    shared.link.stop();
}

#[cfg(test)]
#[path = "ndi_runtime_run_tests.rs"]
mod tests;
