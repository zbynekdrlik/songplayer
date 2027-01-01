//! #404: this node's own HTTPS — the same router as `:8920`, over TLS on
//! `:443`, with a Let's Encrypt certificate the node gets and renews itself
//! (DNS-01 through the Cloudflare DNS API). On the LAN the node's public name
//! then leads straight to the PC, with no tunnel in between. House reference:
//! fohmixer; agreed design: #404 comment 7866926014.
//!
//! - **`:8920` never depends on any of it.** It is bound and served as ever;
//!   a taken port 443, a missing token or a refused certificate is a state on
//!   `GET /api/v1/status` `web_tls` and a WARN, tried again later.
//! - **Off by default:** while `web_tls_name` is empty nothing is bound and
//!   nothing is asked of anyone.
//! - **Both settings are read live** every [`SETTINGS_EVERY`]: a new name
//!   opens the port and asks for its certificate, a cleared one closes it, a
//!   new token is used at once.
//!
//! - **The port is shared** (#448): wstack's `Shared` opens it, or lets another
//!   program of this PC that has it pass this name's visitors on.
//!
//! The certificate itself is `wstack-https`'s (#427): it asks Let's Encrypt,
//! renews and stores. The parts here: `cert.rs` (its store and its token),
//! `listener.rs` (the TLS listener over the Dante guard's), `state.rs` (the
//! status). This file reads the settings and starts and stops a name's port
//! and its `keep`.

mod cert;
pub(crate) mod listener;
mod state;
#[cfg(test)]
pub(crate) mod test_certs;

pub use state::{WebTls, global};

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use sp_core::web_tls::{
    HTTPS_PORT, SETTING_ACME_CF_TOKEN, SETTING_WEB_TLS_NAME, configured_name, configured_token,
};
use sqlx::SqlitePool;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tracing::{debug, info, warn};
use wstack_https::{Https, Kept, Shared, Store};

use crate::dante_guard::{DanteGuard, Side};
use cert::Slot;
use listener::TlsListener;

/// How often the two settings are read again.
pub const SETTINGS_EVERY: Duration = Duration::from_secs(5);
/// The longest a stopped name's open requests are waited for (its port is
/// closed at once).
const DRAIN_WAIT: Duration = Duration::from_secs(2);
/// The longest the app's exit waits for the task's end
/// (`exit_wait::wait_ended`): its own wait above, and a little.
pub const EXIT_WAIT: Duration = Duration::from_secs(3);

/// What wstack is told as the application: the challenge records an attempt
/// left at Cloudflare are known by it.
const APP: &str = "songplayer";

/// Whom a `keep` tells how it stands.
type Tell = Box<dyn Fn(Https) + Send + Sync>;
/// Keeps a name's certificate out of its store: wstack's `keep`.
type Keep = dyn Fn(&str, Store, Tell) -> Kept + Send + Sync;

/// What the node serves and where; the tests point it at their doubles.
pub struct Node {
    pub pool: SqlitePool,
    pub data_dir: PathBuf,
    pub router: Router,
    pub guard: Arc<DanteGuard>,
    pub state: Arc<WebTls>,
    pub addr: SocketAddr,
    pub settings_every: Duration,
    pub keep: Arc<Keep>,
}

/// Starts the node's HTTPS on `router` (module doc) until `shutdown`; the
/// task ends once its port is closed.
#[cfg_attr(test, mutants::skip)] // glue: the real port, guard and `keep` around the tested `run`
pub fn start(
    pool: SqlitePool,
    data_dir: PathBuf,
    router: Router,
    shutdown: broadcast::Receiver<()>,
) -> JoinHandle<()> {
    let node = Node {
        pool,
        data_dir,
        router,
        guard: crate::dante_guard::global().clone(),
        state: global().clone(),
        addr: SocketAddr::from((Ipv4Addr::UNSPECIFIED, HTTPS_PORT)),
        settings_every: SETTINGS_EVERY,
        keep: Arc::new(|name, store, tell| {
            wstack_https::keep(name.into(), APP, state::NO_TOKEN.into(), store, tell)
        }),
    };
    tokio::spawn(run(node, shutdown))
}

/// The two settings as stored: the name (`None` = off) and the token.
async fn read_settings(pool: &SqlitePool) -> Result<(Option<String>, Option<String>), sqlx::Error> {
    let name = crate::db::models::get_setting(pool, SETTING_WEB_TLS_NAME).await?;
    let token = crate::db::models::get_setting(pool, SETTING_ACME_CF_TOKEN).await?;
    Ok((
        configured_name(name.as_deref()),
        configured_token(token.as_deref()),
    ))
}

/// Follows the settings until `shutdown`: one name's HTTPS at a time.
pub async fn run(node: Node, mut shutdown: broadcast::Receiver<()>) {
    let mut serving: Option<Serving> = None;
    let mut unread = false;
    // The token is off the disk, or why it is not.
    let (mut cleared, mut told) = (false, None);
    loop {
        match read_settings(&node.pool).await {
            Ok((name, token)) => {
                unread = false;
                // With a name its `Serving` does it.
                if name.is_some() || token.is_some() {
                    cleared = false;
                } else if !cleared {
                    let dir = node.data_dir.clone();
                    match on_disk(move || cert::forget_token(&dir)).await {
                        Ok(()) => (cleared, told) = (true, None),
                        Err(why) => {
                            tell_once(&mut told, format!("the token cannot be deleted: {why}"));
                        }
                    }
                }
                if serving.as_ref().map(|s| &s.name) != name.as_ref() {
                    if let Some(old) = serving.take() {
                        old.stop().await;
                    }
                    node.state.begin(name.as_deref());
                    serving = name.map(|name| Serving::start(&node, name));
                }
                if let Some(serving) = &mut serving {
                    serving.follow(token).await;
                }
            }
            // What runs is kept: an unreadable database never closes the port.
            Err(e) => {
                let again = std::mem::replace(&mut unread, true);
                if again {
                    debug!(%e, "https: the settings still cannot be read");
                } else {
                    warn!(%e, "https: the settings cannot be read; nothing changes");
                }
            }
        }
        tokio::select! {
            _ = shutdown.recv() => break,
            () = tokio::time::sleep(node.settings_every) => {}
        }
    }
    if let Some(old) = serving {
        old.stop().await;
    }
}

/// One name's running HTTPS: its port and its certificate.
struct Serving {
    name: String,
    data_dir: PathBuf,
    store: Store,
    slot: Arc<Slot>,
    state: Arc<WebTls>,
    keep: Arc<Keep>,
    /// The token as last stored; `None` before the first one.
    token: Option<Option<String>>,
    /// The older SongPlayer's certificate is no matter any more.
    taken_over: bool,
    /// A `keep` runs.
    keeping: bool,
    /// Why the disk did not take something, as logged.
    told: Option<String>,
    stop: watch::Sender<bool>,
    port: JoinHandle<()>,
}

/// Waits until the node's HTTPS is told to stop (or its owner is gone).
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

/// Runs `work` on a blocking thread: flushing a file to the disk can take
/// long, and the async threads also serve the playback's API.
async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let done = tokio::task::spawn_blocking(work).await;
    done.unwrap_or_else(|e| Err(e.to_string()))
}

/// Takes over what an older SongPlayer stored for `name`; the error when the
/// only good certificate can still be there, so that none is asked for in its
/// place.
async fn take_over(data_dir: &Path, name: &str, store: &Store) -> Result<(), String> {
    let (dir, named, to) = (data_dir.to_path_buf(), name.to_string(), store.clone());
    match on_disk(move || Ok(cert::carry_over(&dir, &named, &to))).await? {
        Ok(true) => info!(%name, "https: the stored certificate was taken over"),
        Ok(false) => {}
        Err(cert::Stays { why, waits: true }) => return Err(why),
        // Tried again at the next start.
        Err(cert::Stays { why, .. }) => {
            warn!(%name, "https: an older SongPlayer's file stays on the disk: {why}");
        }
    }
    Ok(())
}

/// Logs why something on the disk did not work, once for each reason; it is
/// tried again at the next look at the settings.
fn tell_once(told: &mut Option<String>, why: String) {
    if told.as_ref() != Some(&why) {
        warn!("https: {why}");
        *told = Some(why);
    }
}

impl Serving {
    fn start(node: &Node, name: String) -> Self {
        let slot = Arc::new(Slot::default());
        let config =
            wstack_https::config(slot.clone()).expect("ring offers the default protocol versions");
        info!(%name, addr = %node.addr, "https: starting");
        let (stop, stop_rx) = watch::channel(false);
        let port = Port {
            addr: node.addr,
            name: name.clone(),
            guard: node.guard.clone(),
            acceptor: TlsAcceptor::from(Arc::new(config)),
            router: node.router.clone(),
            state: node.state.clone(),
            stop: stop_rx,
        };
        Self {
            store: cert::store(&node.data_dir, &name),
            name,
            data_dir: node.data_dir.clone(),
            slot,
            state: node.state.clone(),
            keep: node.keep.clone(),
            token: None,
            taken_over: false,
            keeping: false,
            told: None,
            stop,
            port: tokio::spawn(port.serve()),
        }
    }

    /// The token as stored now: with another one the certificate is kept anew
    /// (wstack uses a changed token at once only then), on the same open port.
    /// What the disk does not take is tried again at the next call.
    async fn follow(&mut self, token: Option<String>) {
        if self.token.as_ref() == Some(&token) {
            return;
        }
        if !self.taken_over {
            if let Err(why) = take_over(&self.data_dir, &self.name, &self.store).await {
                let why = format!("the older certificate cannot be stored: {why}");
                self.state.not_kept(why.clone());
                tell_once(&mut self.told, why);
                return;
            }
            self.taken_over = true;
        }
        let (store, new) = (self.store.clone(), token.clone());
        match on_disk(move || cert::put_token(&store, new.as_deref())).await {
            Ok(()) => {
                self.token = Some(token);
                self.told = None;
            }
            Err(why) => {
                tell_once(&mut self.told, format!("the token cannot be stored: {why}"));
                // The stored certificate is served all the same.
                if self.keeping {
                    return;
                }
            }
        }
        self.keeping = true;
        let (state, number) = (self.state.clone(), self.state.keeping());
        let tell = Box::new(move |https| state.told(number, https));
        self.slot
            .set(Some((self.keep)(&self.name, self.store.clone(), tell)));
    }

    /// Closes the port, waiting at most [`DRAIN_WAIT`] for the open requests,
    /// and ends the `keep`.
    async fn stop(mut self) {
        let _ = self.stop.send(true);
        if tokio::time::timeout(DRAIN_WAIT, &mut self.port)
            .await
            .is_err()
        {
            self.port.abort();
        }
        // An open connection can hold the slot longer than this.
        self.slot.set(None);
        info!(name = %self.name, "https: stopped");
    }
}

/// The port of one name.
struct Port {
    addr: SocketAddr,
    name: String,
    guard: Arc<DanteGuard>,
    acceptor: TlsAcceptor,
    router: Router,
    state: Arc<WebTls>,
    stop: watch::Receiver<bool>,
}

impl Port {
    /// Serves the router on the port until the stop. wstack opens the port, or has another
    /// program of this PC that has it pass this name's visitors on, and goes
    /// on trying while neither works.
    async fn serve(self) {
        let Port {
            addr,
            name,
            guard,
            acceptor,
            router,
            state,
            mut stop,
        } = self;
        let asked = guard.clone();
        let allow = move |from, to| !asked.refuse(Side::Https, Ok(to), from);
        let (told, stopping) = (state.clone(), stop.clone());
        let tell = move |why: Option<String>| {
            // What is told while the port closes counts for nothing.
            if *stopping.borrow() {
                return;
            }
            match why {
                None => {
                    info!(%addr, "https: listening");
                    told.bound(addr);
                }
                Some(why) => {
                    let why = format!("port {} cannot be opened: {why}", addr.port());
                    if told.bind_failed(why.clone()) {
                        warn!("https: {why}");
                    }
                }
            }
        };
        let shared = Shared::open(addr, vec![name], allow, tell);
        let tls = TlsListener::new(shared, addr, guard, acceptor);
        // #405: the caller's address, as on :8920.
        let service = router.into_make_service_with_connect_info::<crate::rig::caller::Caller>();
        let served = axum::serve(tls, service)
            .with_graceful_shutdown(async move {
                stopped(&mut stop).await;
                state.unbound();
            })
            .await;
        if let Err(e) = served {
            warn!(%e, "https: the listener ended");
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
