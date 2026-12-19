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
//! The parts: `cert.rs` (the store, the served certificate), `cloudflare.rs`
//! and `acme.rs` (one attempt at a certificate), `keeper.rs` (when one is
//! made), `listener.rs` (the TLS listener over the Dante guard's),
//! `state.rs` (the status). This file reads the settings and starts and stops
//! the two tasks of a name: its listener and its keeper.

mod acme;
mod cert;
mod cloudflare;
mod http;
mod keeper;
mod listener;
mod state;
#[cfg(test)]
pub(crate) mod test_certs;

pub use state::{WebTls, global};

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use sp_core::web_tls::{
    HTTPS_PORT, SETTING_ACME_CF_TOKEN, SETTING_WEB_TLS_NAME, configured_name, configured_token,
};
use sqlx::SqlitePool;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tracing::{debug, info, warn};

use crate::dante_guard::{DanteGuard, GuardedListener};
use acme::{Acme, stopped};
use cert::{CertStore, ServedCert};
use keeper::Keeper;
use listener::TlsListener;

/// How often the two settings are read again.
pub const SETTINGS_EVERY: Duration = Duration::from_secs(5);
/// How long after a failed bind the port is tried again.
pub const BIND_RETRY: Duration = Duration::from_secs(60);
/// The longest a stopped name's tasks are waited for (the keeper removes its
/// challenge record, open requests end) before they are cut off.
const STOP_WAIT: Duration = Duration::from_secs(10);

/// Makes a name's ACME client.
type MakeAcme = dyn Fn(&str, CertStore) -> Acme + Send + Sync;

/// What the node serves and where; the tests point it at their doubles.
pub struct Node {
    pub pool: SqlitePool,
    pub data_dir: PathBuf,
    pub router: Router,
    pub guard: Arc<DanteGuard>,
    pub state: Arc<WebTls>,
    pub addr: SocketAddr,
    pub settings_every: Duration,
    pub bind_retry: Duration,
    pub acme: Box<MakeAcme>,
}

/// Starts the node's HTTPS on `router` (module doc) until `shutdown`.
#[cfg_attr(test, mutants::skip)] // glue: the real port, guard, CA and API around the tested `run`
pub fn start(
    pool: SqlitePool,
    data_dir: PathBuf,
    router: Router,
    shutdown: broadcast::Receiver<()>,
) {
    let node = Node {
        pool,
        data_dir,
        router,
        guard: crate::dante_guard::global().clone(),
        state: global().clone(),
        addr: SocketAddr::from((Ipv4Addr::UNSPECIFIED, HTTPS_PORT)),
        settings_every: SETTINGS_EVERY,
        bind_retry: BIND_RETRY,
        acme: Box::new(|name, store| Acme::new(name, store, http::HttpClient::new())),
    };
    tokio::spawn(run(node, shutdown));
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
    loop {
        match read_settings(&node.pool).await {
            Ok((name, token)) => {
                unread = false;
                if serving.as_ref().map(|s| &s.name) != name.as_ref() {
                    if let Some(old) = serving.take() {
                        old.stop().await;
                    }
                    node.state.begin(name.as_deref());
                    serving = name.map(|name| Serving::start(&node, name, token.clone()));
                }
                if let Some(serving) = &serving {
                    serving.set_token(token);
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

/// One name's running HTTPS: its listener and its certificate's keeper.
struct Serving {
    name: String,
    token: watch::Sender<Option<String>>,
    stop: watch::Sender<bool>,
    tasks: [JoinHandle<()>; 2],
}

impl Serving {
    fn start(node: &Node, name: String, token: Option<String>) -> Self {
        let served = Arc::new(ServedCert::default());
        let acceptor = TlsAcceptor::from(cert::server_config(served.clone()));
        let acme = (node.acme)(&name, CertStore::new(&node.data_dir, &name));
        info!(%name, addr = %node.addr, "https: starting");
        let (token, token_rx) = watch::channel(token);
        let (stop, stop_rx) = watch::channel(false);
        let keeper = Keeper {
            acme,
            served,
            state: node.state.clone(),
            token: token_rx,
            stop: stop_rx.clone(),
        };
        let port = Port {
            addr: node.addr,
            guard: node.guard.clone(),
            acceptor,
            router: node.router.clone(),
            state: node.state.clone(),
            retry: node.bind_retry,
            stop: stop_rx,
        };
        Self {
            name,
            token,
            stop,
            tasks: [tokio::spawn(port.serve()), tokio::spawn(keeper.run())],
        }
    }

    /// The token as stored now; a changed one wakes the keeper.
    fn set_token(&self, token: Option<String>) {
        self.token.send_if_modified(|current| {
            let changed = *current != token;
            *current = token;
            changed
        });
    }

    /// Closes the port, ends both tasks and waits for them, at most
    /// [`STOP_WAIT`] each.
    async fn stop(self) {
        let _ = self.stop.send(true);
        for mut task in self.tasks {
            if tokio::time::timeout(STOP_WAIT, &mut task).await.is_err() {
                task.abort();
            }
        }
        info!(name = %self.name, "https: stopped");
    }
}

/// The port of one name.
struct Port {
    addr: SocketAddr,
    guard: Arc<DanteGuard>,
    acceptor: TlsAcceptor,
    router: Router,
    state: Arc<WebTls>,
    retry: Duration,
    stop: watch::Receiver<bool>,
}

impl Port {
    /// Opens the port (a taken one is tried again every `retry`) and serves
    /// the router on it until the stop.
    async fn serve(mut self) {
        let listener = loop {
            let opened = TcpListener::bind(self.addr)
                .await
                .and_then(|listener| Ok((listener.local_addr()?, listener)));
            match opened {
                Ok((addr, listener)) => {
                    info!(%addr, "https: listening");
                    self.state.bound(addr);
                    break listener;
                }
                Err(e) => {
                    let why = format!("port {} cannot be opened: {e}", self.addr.port());
                    if self.state.bind_failed(why.clone()) {
                        warn!(retry_s = self.retry.as_secs(), "https: {why}");
                    }
                }
            }
            tokio::select! {
                () = stopped(&mut self.stop) => return,
                () = tokio::time::sleep(self.retry) => {}
            }
        };
        let tls = TlsListener::new(GuardedListener::new(listener, self.guard), self.acceptor);
        let (state, mut stop) = (self.state, self.stop);
        let served = axum::serve(tls, self.router)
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
