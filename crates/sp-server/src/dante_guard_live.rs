//! #255 item C, the live part: the process-wide guard (the refused set +
//! each listener's refusal counter), the axum 0.8 `Listener` wrapper that
//! drops a refused connection before a byte is read, and the task that keeps
//! the set current. #382: the set is computed from one read of the PC's
//! addresses ([`DanteGuard::observe`]); the task reads them every second, and
//! whoever must not act on an older one (NDI's address watch, `sp.local`)
//! reads them itself ([`current`]). It stands before HTTP `:8920` and, #404, the node's own
//! HTTPS `:443` ([`Side`]); #410 deleted the :4456 obs-websocket facade.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tracing::{info, warn};

use sp_core::audio_outputs::DanteDest;

use super::leg::{Iface, NicNets, all_known, lost_nets, nic_nets, typed_ips};
use super::{Cidr, ENV_DANTE_SUBNET, dante_dests, env_subnets, refused_set, refuses, warn_due};

/// How often the refresh task re-reads the PC's addresses.
const REFRESH_EVERY: Duration = Duration::from_secs(1);
/// ... and, every this many of those, the Dante outputs from the settings.
const OUTPUTS_EVERY: u32 = 10;

/// The listener a connection came in on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// `:8920` (the dashboard + API).
    Http,
    /// `:443`, the same router over TLS (`web_tls`).
    Https,
}

impl Side {
    /// Its name in the log, and on the status.
    fn name(self) -> &'static str {
        match self {
            Side::Http => "http",
            Side::Https => "https",
        }
    }
}

/// `dante_refusals` on `GET /api/v1/status`: connections refused since the
/// start, per listener ([`Side`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DanteRefusals {
    pub http: u64,
    #[serde(default)]
    pub https: u64,
}

#[derive(Default)]
struct Refusals {
    count: AtomicU64,
    last_warn: Mutex<Option<Instant>>,
}

/// What the guard knows (#382).
#[derive(Default)]
struct Known {
    /// `DANTE_SUBNET`'s subnets.
    env: Vec<Cidr>,
    /// The enabled Dante outputs' places; `None` until they were read once.
    outputs: Option<Vec<DanteDest>>,
    /// The named adapters' subnets as of the last read.
    nics: Vec<NicNets>,
    set: Vec<Cidr>,
    /// The PC's addresses as of the last read; another `Arc` only when they
    /// changed.
    adapters: Option<Arc<Vec<Iface>>>,
}

/// One read of the PC's addresses and what it says of the Dante network.
#[derive(Debug, Clone)]
pub struct LanView {
    pub adapters: Arc<Vec<Iface>>,
    /// The refused subnets.
    pub refused: Vec<Cidr>,
    /// Which card is Dante's is known: the outputs were read and each typed
    /// address is held (`leg::all_known`).
    pub known: bool,
}

/// The refused set + each listener's counter.
#[derive(Default)]
pub struct DanteGuard {
    set: RwLock<Known>,
    /// Held over a read of the addresses and its evaluation, so an older
    /// read never replaces a newer one.
    reading: Mutex<()>,
    http: Refusals,
    https: Refusals,
}

impl DanteGuard {
    pub fn new(set: Vec<Cidr>) -> Self {
        Self {
            set: RwLock::new(Known {
                set,
                ..Known::default()
            }),
            ..Self::default()
        }
    }

    fn known(&self) -> std::sync::RwLockWriteGuard<'_, Known> {
        self.set.write().unwrap_or_else(|p| p.into_inner())
    }

    /// The env's subnets and the enabled Dante outputs, as the settings say;
    /// the next [`observe`](Self::observe) applies them.
    pub fn configure(&self, env: Vec<Cidr>, outputs: Vec<DanteDest>) {
        let mut now = self.known();
        now.env = env;
        now.outputs = Some(outputs);
    }

    /// Read the PC's addresses with `read` and judge them: the refused set
    /// follows at once. A failed read changes nothing.
    pub fn observe(
        &self,
        read: impl FnOnce() -> std::io::Result<Vec<Iface>>,
    ) -> std::io::Result<LanView> {
        let _one_at_a_time = self.reading.lock().unwrap_or_else(|p| p.into_inner());
        let ifaces = read()?;
        let mut now = self.known();
        let adapters = match &now.adapters {
            Some(last) if **last == ifaces => Arc::clone(last),
            _ => Arc::new(ifaces),
        };
        now.adapters = Some(Arc::clone(&adapters));
        let Some(outputs) = now.outputs.clone() else {
            return Ok(LanView {
                adapters,
                refused: now.set.clone(),
                known: false,
            });
        };
        now.nics = nic_nets(&outputs, &adapters, &now.nics);
        let held: Vec<_> = adapters.iter().map(|i| (i.ip, i.prefix)).collect();
        let mut set = refused_set(&now.env, &typed_ips(&outputs), &held, &now.set);
        let lost = lost_nets(&outputs, &adapters, &now.nics, &now.set);
        let named = now.nics.iter().flat_map(|n| n.nets.iter().chain(&n.shared));
        for net in named.chain(&lost) {
            if !set.contains(net) {
                set.push(*net);
            }
        }
        if now.set != set {
            let shown: Vec<String> = set.iter().map(Cidr::to_string).collect();
            info!(subnets = ?shown, "dante guard: refusing connections that arrive on these subnets");
        }
        now.set.clone_from(&set);
        Ok(LanView {
            known: all_known(&outputs, &adapters, &now.nics),
            adapters,
            refused: set,
        })
    }

    /// The PC's addresses as last read (`None`: never yet). Cheap: the Dante
    /// output asks at every poll.
    pub fn adapters(&self) -> Option<Arc<Vec<Iface>>> {
        let now = self.set.read().unwrap_or_else(|p| p.into_inner());
        now.adapters.clone()
    }

    /// Replace the set; `true` when it changed.
    pub fn set_subnets(&self, set: Vec<Cidr>) -> bool {
        let mut now = self.known();
        let changed = now.set != set;
        now.set = set;
        changed
    }

    pub fn subnets(&self) -> Vec<Cidr> {
        let now = self.set.read().unwrap_or_else(|p| p.into_inner());
        now.set.clone()
    }

    /// Whether to refuse a connection accepted on `side` (its own local
    /// address, its peer): counted, and logged at most once per minute and
    /// listener. An unreadable local address is served.
    pub fn refuse(&self, side: Side, local: std::io::Result<SocketAddr>, peer: SocketAddr) -> bool {
        let Ok(local) = local else {
            return false;
        };
        if !refuses(&self.subnets(), local.ip()) {
            return false;
        }
        let refusals = match side {
            Side::Http => &self.http,
            Side::Https => &self.https,
        };
        refusals.count.fetch_add(1, Ordering::Relaxed);
        let now = Instant::now();
        let mut last = refusals.last_warn.lock().unwrap_or_else(|p| p.into_inner());
        if warn_due(*last, now) {
            *last = Some(now);
            warn!(
                listener = side.name(),
                %peer,
                %local,
                refused = refusals.count.load(Ordering::Relaxed),
                "dante guard: refused a connection that arrived on the Dante network"
            );
        }
        true
    }

    pub fn refusals(&self) -> DanteRefusals {
        DanteRefusals {
            http: self.http.count.load(Ordering::Relaxed),
            https: self.https.count.load(Ordering::Relaxed),
        }
    }
}

/// The process-wide guard both listeners ask (empty until [`start`]'s first
/// pass).
pub fn global() -> &'static Arc<DanteGuard> {
    static GUARD: OnceLock<Arc<DanteGuard>> = OnceLock::new();
    GUARD.get_or_init(|| Arc::new(DanteGuard::default()))
}

/// A `TcpListener` whose `accept` drops (unread, unanswered) every
/// connection the guard refuses and returns the next one it serves.
pub struct GuardedListener {
    inner: TcpListener,
    guard: Arc<DanteGuard>,
    side: Side,
}

impl GuardedListener {
    /// `inner` behind `guard`, its refusals counted and named as `side`'s.
    pub fn new(inner: TcpListener, guard: Arc<DanteGuard>, side: Side) -> Self {
        Self { inner, guard, side }
    }
}

impl axum::serve::Listener for GuardedListener {
    type Io = TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        loop {
            let (stream, peer) = axum::serve::Listener::accept(&mut self.inner).await;
            if !self.guard.refuse(self.side, stream.local_addr(), peer) {
                return (stream, peer);
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.inner.local_addr()
    }
}

/// The PC's addresses read now, judged by the process-wide guard; `None`
/// when they cannot be listed.
#[cfg_attr(test, mutants::skip)] // glue: the OS's interface table; `observe` is tested
pub fn current() -> Option<LanView> {
    match global().observe(crate::mdns::interfaces) {
        Ok(view) => Some(view),
        Err(e) => {
            warn!(%e, "dante guard: listing the interfaces failed; the set is kept");
            None
        }
    }
}

/// Start the refresh task (`DANTE_SUBNET` read once, here). Its first pass
/// is done when this returns, so what starts after it knows the Dante
/// network.
#[cfg_attr(test, mutants::skip)] // glue: env + DB + interfaces; the set is `observe`'s
pub async fn start(pool: SqlitePool, shutdown: broadcast::Receiver<()>) {
    let env = match env_subnets(std::env::var(ENV_DANTE_SUBNET).ok().as_deref()) {
        Ok(env) => env,
        Err(e) => {
            warn!(error = %e, "dante guard: {ENV_DANTE_SUBNET} ignored");
            Vec::new()
        }
    };
    read_outputs(&pool, &env).await;
    read_addresses().await;
    tokio::spawn(run(pool, env, shutdown));
}

#[cfg_attr(test, mutants::skip)] // glue around the two reads
async fn run(pool: SqlitePool, env: Vec<Cidr>, mut shutdown: broadcast::Receiver<()>) {
    for pass in 1u32.. {
        tokio::select! {
            _ = shutdown.recv() => break,
            _ = tokio::time::sleep(REFRESH_EVERY) => {}
        }
        if pass.is_multiple_of(OUTPUTS_EVERY) {
            read_outputs(&pool, &env).await;
        }
        read_addresses().await;
    }
}

#[cfg_attr(test, mutants::skip)] // glue: the DB read
async fn read_outputs(pool: &SqlitePool, env: &[Cidr]) {
    match crate::playback::audio_out_config::load(pool).await {
        Ok(settings) => global().configure(env.to_vec(), dante_dests(&settings.entries)),
        Err(e) => warn!(%e, "dante guard: reading the audio outputs failed; the set is kept"),
    }
}

/// [`current`] off the runtime's threads (the interface list is a system
/// call of some ms on Windows).
#[cfg_attr(test, mutants::skip)] // glue
async fn read_addresses() {
    if let Err(e) = tokio::task::spawn_blocking(current).await {
        warn!(%e, "dante guard: the read of the interfaces failed");
    }
}

#[cfg(test)]
#[path = "dante_guard_live_tests.rs"]
mod tests;
