//! #255 item C, the live part: the process-wide guard (the refused set +
//! each listener's refusal counter), the axum 0.8 `Listener` wrapper that
//! drops a refused connection before a byte is read, and the task that keeps
//! the set current. #382: the set is computed from one read of the PC's
//! addresses ([`DanteGuard::observe_with`]); the task reads them every second, and
//! whoever must not act on an older one (NDI's address watch, `sp.local`)
//! reads them itself ([`current`]). It stands before HTTP `:8920` and, #404, the node's own
//! HTTPS `:443` ([`Side`]); #410 deleted the :4456 obs-websocket facade.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, oneshot, watch};
use tracing::{info, warn};

use sp_core::audio_outputs::DanteDest;

use super::leg::{
    Iface, NicNets, adapter_exists, all_but_lan, all_known, lost_nets, never_seen, nic_nets,
    typed_ips,
};
use super::{Cidr, ENV_DANTE_SUBNET, dante_dests, env_subnets, refused_set, refuses, warn_due};

/// How often the refresh task re-reads the PC's addresses.
const REFRESH_EVERY: Duration = Duration::from_secs(1);
/// ... and, every this many of those, the Dante outputs from the settings.
const OUTPUTS_EVERY: u32 = 10;
/// How long the start waits for the first pass.
const FIRST_PASS_WAIT: Duration = Duration::from_secs(5);
/// A connection on an unlisted address reads the addresses again, at most
/// once in this time and for at most [`REREAD_WAIT`].
const REREAD_EVERY: Duration = Duration::from_millis(100);
const REREAD_WAIT: Duration = Duration::from_secs(1);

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
    /// The refresh task runs, so an unjudged guard is not "nothing refused"
    /// ([`DanteGuard::expect_outputs`]).
    expected: bool,
    /// The outputs were judged against a read of the addresses.
    judged: bool,
    /// [`LanView::known`] of the last read.
    known: bool,
}

impl Known {
    /// The last read and what it said; `None` before the first.
    fn view(&self) -> Option<LanView> {
        Some(LanView {
            adapters: Arc::clone(self.adapters.as_ref()?),
            refused: self.set.clone(),
            known: self.known,
        })
    }
}

/// The one listing in flight, over when dropped (after a panic too).
struct Listing<'a>(&'a DanteGuard);

impl Drop for Listing<'_> {
    fn drop(&mut self) {
        self.0.listing.store(false, Ordering::SeqCst);
        self.0.listed.send_replace(());
    }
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
    /// A listing of the addresses runs. One at a time: an older one never
    /// replaces a newer one, and one that hangs in Windows holds one thread.
    listing: AtomicBool,
    /// Told at the end of every listing.
    listed: watch::Sender<()>,
    /// The listings fail or hang; said once, and once when they work again.
    failing: AtomicBool,
    /// When a connection last asked for a read.
    reread: Mutex<Option<Instant>>,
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

    /// From now on, until the outputs were read and judged, the Dante card is
    /// unknown: only loopback and the default route's address are served.
    pub fn expect_outputs(&self) {
        self.known().expected = true;
    }

    /// Whether the outputs were read once.
    pub fn configured(&self) -> bool {
        let now = self.set.read().unwrap_or_else(|p| p.into_inner());
        now.outputs.is_some()
    }

    /// The env's subnets and the enabled Dante outputs, as the settings say;
    /// the next read applies them.
    pub fn configure(&self, env: Vec<Cidr>, outputs: Vec<DanteDest>) {
        let mut now = self.known();
        now.env = env;
        now.outputs = Some(outputs);
    }

    /// Read the PC's addresses with `read` and judge them: the refused set
    /// follows at once. A failed read changes nothing. While another listing
    /// runs, `read` is not called and the last reading is the answer (an
    /// error before the first one).
    fn observe_pc(
        &self,
        read: impl FnOnce() -> std::io::Result<Vec<Iface>>,
    ) -> std::io::Result<LanView> {
        self.observe_with(read, adapter_exists, crate::mdns::default_route_ipv4)
    }

    /// [`observe_pc`](Self::observe_pc) on a scripted PC whose Windows is not
    /// asked anything.
    #[cfg(test)]
    pub(crate) fn observe(
        &self,
        read: impl FnOnce() -> std::io::Result<Vec<Iface>>,
    ) -> std::io::Result<LanView> {
        self.observe_with(read, |_| None, || None)
    }

    /// `exists` (does Windows know the adapter) and `route` (the default
    /// route's address) are asked only while a named adapter was never seen.
    fn observe_with(
        &self,
        read: impl FnOnce() -> std::io::Result<Vec<Iface>>,
        exists: impl Fn(&str) -> Option<bool>,
        route: impl FnOnce() -> Option<Ipv4Addr>,
    ) -> std::io::Result<LanView> {
        if self.listing.swap(true, Ordering::SeqCst) {
            let now = self.set.read().unwrap_or_else(|p| p.into_inner());
            let last = now.view();
            return last.ok_or_else(|| std::io::ErrorKind::WouldBlock.into());
        }
        let _listing = Listing(self);
        let ifaces = read().inspect_err(|e| self.failed(e))?;
        if self.failing.swap(false, Ordering::SeqCst) {
            info!("dante guard: the PC's addresses can be listed again");
        }
        // Asked before the lock: the Dante output's thread reads it.
        let (outputs, nics) = {
            let now = self.set.read().unwrap_or_else(|p| p.into_inner());
            (now.outputs.clone().unwrap_or_default(), now.nics.clone())
        };
        let nics = nic_nets(&outputs, &ifaces, &nics);
        let gone = never_seen(&nics, &ifaces)
            .iter()
            .any(|nic| exists(nic) == Some(false));
        let unnamed = if gone {
            all_but_lan(&ifaces, route())
        } else {
            Vec::new()
        };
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
        for net in named.chain(&lost).chain(&unnamed) {
            if !set.contains(net) {
                set.push(*net);
            }
        }
        let known = all_known(&outputs, &adapters, &now.nics);
        let changed = now.set != set;
        now.set.clone_from(&set);
        now.judged = true;
        now.known = known;
        // The Dante output's thread reads this lock at every poll: a log
        // line's write never holds it.
        drop(now);
        if changed {
            let shown: Vec<String> = set.iter().map(Cidr::to_string).collect();
            info!(subnets = ?shown, unknown_adapter = gone, "dante guard: refusing connections that arrive on these subnets (unknown_adapter=true: no adapter has the Dante output's name, so only the default route's address is served)");
        }
        Ok(LanView {
            known,
            adapters,
            refused: set,
        })
    }

    /// The PC's addresses could not be listed: said once a failure spell.
    fn failed(&self, why: impl std::fmt::Display) {
        if !self.failing.swap(true, Ordering::SeqCst) {
            warn!(%why, "dante guard: the PC's addresses cannot be listed; the last list and the refused subnets are kept until they can");
        }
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

    /// Whether `ip` is on none of the PC's adapters as last read.
    fn unlisted(&self, ip: IpAddr) -> bool {
        let IpAddr::V4(ip) = ip.to_canonical() else {
            return false; // the guard judges IPv4 alone
        };
        self.adapters()
            .is_none_or(|list| list.iter().all(|i| i.ip != ip))
    }

    /// [`refuse`](Self::refuse) a connection, `read` listing the addresses
    /// again first when its own is not among the last ones: a named adapter's
    /// new address is Dante's from its first connection on, not from the
    /// refresh task's next pass. Bounded ([`REREAD_EVERY`], [`REREAD_WAIT`]).
    pub async fn judge(
        self: &Arc<Self>,
        side: Side,
        local: std::io::Result<SocketAddr>,
        peer: SocketAddr,
        read: impl FnOnce() -> std::io::Result<Vec<Iface>> + Send + 'static,
    ) -> bool {
        if let Ok(local) = &local
            && self.unlisted(local.ip())
        {
            self.list_again(local.ip(), read).await;
        }
        self.refuse(side, local, peer)
    }

    /// Wait for a reading newer than the connection on `ip`: the listing in
    /// flight, then, if that one lacks `ip` too, `read`. While listings hang
    /// nobody waits again: the last reading stands.
    async fn list_again(
        self: &Arc<Self>,
        ip: IpAddr,
        read: impl FnOnce() -> std::io::Result<Vec<Iface>> + Send + 'static,
    ) {
        const HANGS: &str = "the listing did not answer in time";
        let mut listed = self.listed.subscribe();
        if self.listing.load(Ordering::SeqCst) {
            if self.failing.load(Ordering::SeqCst) {
                return;
            }
            if tokio::time::timeout(REREAD_WAIT, listed.changed())
                .await
                .is_err()
            {
                return self.failed(HANGS);
            }
            if !self.unlisted(ip) {
                return;
            }
        }
        if !self.reread_due() {
            return;
        }
        let guard = Arc::clone(self);
        let reading = tokio::task::spawn_blocking(move || guard.observe_pc(read).map(drop));
        if tokio::time::timeout(REREAD_WAIT, reading).await.is_err() {
            self.failed(HANGS); // any other failure `observe_pc` told
        }
    }

    fn reread_due(&self) -> bool {
        let now = Instant::now();
        let mut last = self.reread.lock().unwrap_or_else(|p| p.into_inner());
        let due = last.is_none_or(|l| now.duration_since(l) >= REREAD_EVERY);
        if due {
            *last = Some(now);
        }
        due
    }

    /// Whether to refuse a connection accepted on `side` (its own local
    /// address, its peer): counted, and logged at most once per minute and
    /// listener. An unreadable local address is served.
    pub fn refuse(&self, side: Side, local: std::io::Result<SocketAddr>, peer: SocketAddr) -> bool {
        self.refuse_with(side, local, peer, crate::mdns::default_route_ipv4)
    }

    /// `route`: the default route's address, asked only before the first
    /// judgement ([`expect_outputs`](Self::expect_outputs)).
    fn refuse_with(
        &self,
        side: Side,
        local: std::io::Result<SocketAddr>,
        peer: SocketAddr,
        route: impl FnOnce() -> Option<Ipv4Addr>,
    ) -> bool {
        let Ok(local) = local else {
            return false;
        };
        let unjudged = {
            let now = self.set.read().unwrap_or_else(|p| p.into_inner());
            now.expected && !now.judged
        };
        let ip = local.ip().to_canonical();
        let unknown = unjudged && !ip.is_loopback() && route().map(IpAddr::V4) != Some(ip);
        if !unknown && !refuses(&self.subnets(), ip) {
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
                unknown,
                "dante guard: refused a connection that arrived on the Dante network (unknown=true: the Dante card is not known yet and this is not the default route's address)"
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
            let local = stream.local_addr();
            let read = crate::mdns::interfaces;
            if !self.guard.judge(self.side, local, peer, read).await {
                return (stream, peer);
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.inner.local_addr()
    }
}

/// The PC's addresses read now (while another listing runs: as last read),
/// judged by the process-wide guard; `None` when they cannot be listed.
#[cfg_attr(test, mutants::skip)] // glue: the OS's interface table; `observe_with` is tested
pub fn current() -> Option<LanView> {
    global().observe_pc(crate::mdns::interfaces).ok()
}

/// Start the refresh task (`DANTE_SUBNET` read once, here). Its first pass
/// is done when this returns, so what starts after it knows the Dante
/// network; after [`FIRST_PASS_WAIT`] the start goes on without it, the LAN
/// services then answer on the default route's address alone until the task
/// has judged.
#[cfg_attr(test, mutants::skip)] // glue: env + DB + interfaces; the set is `observe_with`'s
pub async fn start(pool: SqlitePool, shutdown: broadcast::Receiver<()>) {
    let env = match env_subnets(std::env::var(ENV_DANTE_SUBNET).ok().as_deref()) {
        Ok(env) => env,
        Err(e) => {
            warn!(error = %e, "dante guard: {ENV_DANTE_SUBNET} ignored");
            Vec::new()
        }
    };
    global().expect_outputs();
    let (done, first) = oneshot::channel();
    tokio::spawn(run(pool, env, shutdown, done));
    if !first_pass_done(first).await {
        warn!(
            "dante guard: the outputs and addresses were not read within {FIRST_PASS_WAIT:?}; the start goes on, the LAN services answer on the default route's address only until they are"
        );
    }
}

/// Whether the task said its first pass is done within [`FIRST_PASS_WAIT`].
async fn first_pass_done(first: oneshot::Receiver<()>) -> bool {
    matches!(
        tokio::time::timeout(FIRST_PASS_WAIT, first).await,
        Ok(Ok(()))
    )
}

/// Whether refresh pass `pass` reads the outputs: every one until they were
/// read once, then every [`OUTPUTS_EVERY`].
fn outputs_due(pass: u32, configured: bool) -> bool {
    !configured || pass.is_multiple_of(OUTPUTS_EVERY)
}

#[cfg_attr(test, mutants::skip)] // glue around the two reads
async fn run(
    pool: SqlitePool,
    env: Vec<Cidr>,
    mut shutdown: broadcast::Receiver<()>,
    done: oneshot::Sender<()>,
) {
    read_outputs(&pool, &env).await;
    read_addresses(FIRST_PASS_WAIT).await;
    let _ = done.send(()); // the start may have gone on without it
    for pass in 1u32.. {
        tokio::select! {
            _ = shutdown.recv() => break,
            _ = tokio::time::sleep(REFRESH_EVERY) => {}
        }
        if outputs_due(pass, global().configured()) {
            read_outputs(&pool, &env).await;
        }
        read_addresses(REREAD_WAIT).await;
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
/// call of some ms on Windows). One that hangs is left behind after `wait`:
/// the outputs are still read, and no second one starts beside it.
#[cfg_attr(test, mutants::skip)] // glue
async fn read_addresses(wait: Duration) {
    match tokio::time::timeout(wait, tokio::task::spawn_blocking(current)).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => global().failed(e),
        Err(e) => global().failed(e),
    }
}

#[cfg(test)]
#[path = "dante_guard_live_tests.rs"]
mod tests;
