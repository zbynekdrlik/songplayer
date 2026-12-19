//! #255 item C, the live part: the process-wide guard (the refused set +
//! the HTTP listener's refusal counter), the axum 0.8 `Listener` wrapper
//! that drops a refused connection before a byte is read, and the task that
//! keeps the set current. #410 deleted the second listener it guarded, the
//! :4456 obs-websocket facade.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tracing::{info, warn};

use super::{Cidr, ENV_DANTE_SUBNET, dante_ips, env_subnets, refused_set, refuses, warn_due};

/// How often the refresh task re-reads the Dante outputs and the
/// interfaces.
const REFRESH_EVERY: Duration = Duration::from_secs(10);

/// `dante_refusals` on `GET /api/v1/status`: connections refused since the
/// start on HTTP `:8920` (the dashboard + API).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DanteRefusals {
    pub http: u64,
}

#[derive(Default)]
struct Refusals {
    count: AtomicU64,
    last_warn: Mutex<Option<Instant>>,
}

/// The refused set + the counter.
#[derive(Default)]
pub struct DanteGuard {
    set: RwLock<Vec<Cidr>>,
    http: Refusals,
}

impl DanteGuard {
    pub fn new(set: Vec<Cidr>) -> Self {
        Self {
            set: RwLock::new(set),
            ..Self::default()
        }
    }

    /// Replace the set; `true` when it changed.
    pub fn set_subnets(&self, set: Vec<Cidr>) -> bool {
        let mut now = self.set.write().unwrap_or_else(|p| p.into_inner());
        let changed = *now != set;
        *now = set;
        changed
    }

    pub fn subnets(&self) -> Vec<Cidr> {
        self.set.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Whether to refuse a connection accepted on HTTP (its own local
    /// address, its peer): counted, and logged at most once per minute. An
    /// unreadable local address is served.
    pub fn refuse(&self, local: std::io::Result<SocketAddr>, peer: SocketAddr) -> bool {
        let Ok(local) = local else {
            return false;
        };
        if !refuses(&self.subnets(), local.ip()) {
            return false;
        }
        let side = &self.http;
        side.count.fetch_add(1, Ordering::Relaxed);
        let now = Instant::now();
        let mut last = side.last_warn.lock().unwrap_or_else(|p| p.into_inner());
        if warn_due(*last, now) {
            *last = Some(now);
            warn!(
                listener = "http",
                %peer,
                %local,
                refused = side.count.load(Ordering::Relaxed),
                "dante guard: refused a connection that arrived on the Dante network"
            );
        }
        true
    }

    pub fn refusals(&self) -> DanteRefusals {
        DanteRefusals {
            http: self.http.count.load(Ordering::Relaxed),
        }
    }
}

/// The process-wide guard the HTTP listener asks (empty until the refresh
/// task's first pass).
pub fn global() -> &'static Arc<DanteGuard> {
    static GUARD: OnceLock<Arc<DanteGuard>> = OnceLock::new();
    GUARD.get_or_init(|| Arc::new(DanteGuard::default()))
}

/// A `TcpListener` whose `accept` drops (unread, unanswered) every
/// connection the guard refuses and returns the next one it serves.
pub struct GuardedListener {
    inner: TcpListener,
    guard: Arc<DanteGuard>,
}

impl GuardedListener {
    pub fn new(inner: TcpListener, guard: Arc<DanteGuard>) -> Self {
        Self { inner, guard }
    }
}

impl axum::serve::Listener for GuardedListener {
    type Io = TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        loop {
            let (stream, peer) = axum::serve::Listener::accept(&mut self.inner).await;
            if !self.guard.refuse(stream.local_addr(), peer) {
                return (stream, peer);
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.inner.local_addr()
    }
}

/// Start the refresh task (`DANTE_SUBNET` read once, here).
#[cfg_attr(test, mutants::skip)] // glue: env + DB + interfaces; the set is `refused_set`
pub fn start(pool: SqlitePool, shutdown: broadcast::Receiver<()>) {
    let env = match env_subnets(std::env::var(ENV_DANTE_SUBNET).ok().as_deref()) {
        Ok(env) => env,
        Err(e) => {
            warn!(error = %e, "dante guard: {ENV_DANTE_SUBNET} ignored");
            Vec::new()
        }
    };
    tokio::spawn(run(pool, env, shutdown));
}

#[cfg_attr(test, mutants::skip)] // glue around `refresh`
async fn run(pool: SqlitePool, env: Vec<Cidr>, mut shutdown: broadcast::Receiver<()>) {
    loop {
        refresh(&pool, &env).await;
        tokio::select! {
            _ = shutdown.recv() => break,
            _ = tokio::time::sleep(REFRESH_EVERY) => {}
        }
    }
}

#[cfg_attr(test, mutants::skip)] // glue: reads, then the tested `refused_set`
async fn refresh(pool: &SqlitePool, env: &[Cidr]) {
    let entries = match crate::playback::audio_out_config::load(pool).await {
        Ok(settings) => settings.entries,
        Err(e) => {
            warn!(%e, "dante guard: reading the audio outputs failed; the set is kept");
            return;
        }
    };
    let ifaces: Vec<(Ipv4Addr, u8)> = match if_addrs::get_if_addrs() {
        Ok(list) => list
            .into_iter()
            .filter_map(|i| match i.addr {
                if_addrs::IfAddr::V4(v4) => Some((v4.ip, v4.prefixlen)),
                if_addrs::IfAddr::V6(_) => None,
            })
            .collect(),
        Err(e) => {
            warn!(%e, "dante guard: listing the interfaces failed; the set is kept");
            return;
        }
    };
    let set = refused_set(env, &dante_ips(&entries), &ifaces, &global().subnets());
    if global().set_subnets(set.clone()) {
        let shown: Vec<String> = set.iter().map(Cidr::to_string).collect();
        info!(subnets = ?shown, "dante guard: refusing connections that arrive on these subnets");
    }
}

#[cfg(test)]
#[path = "dante_guard_live_tests.rs"]
mod tests;
