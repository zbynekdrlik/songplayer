//! #404: the TLS listener: an `axum::serve::Listener` over wstack's shared port
//! (#448), behind the Dante guard (#255: a connection that arrived on the
//! Dante network is dropped here too), so the same router is served by the same `axum::serve` as
//! `:8920`.
//!
//! `accept` hands out finished handshakes only. Each handshake runs on a task
//! of its own, so a client that stalls in one holds up nobody: it is dropped
//! after [`HANDSHAKE_LIMIT`]. At most [`MAX_HANDSHAKES`] are open at once;
//! further ones wait until one ends. Until a client has said its whole
//! ClientHello it is wstack's: 10 s too, and no bound on their number. A failed
//! handshake (a port scan, a client that refuses the certificate) is a debug
//! line.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::serve::Listener;
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;
use tracing::debug;
use wstack_https::{Shared, Visit, Visitor};

use crate::dante_guard::{DanteGuard, Side};

/// The longest a handshake may take.
pub const HANDSHAKE_LIMIT: Duration = Duration::from_secs(10);
/// The most handshakes open at once.
pub const MAX_HANDSHAKES: usize = 64;

type Connection = (TlsStream<Visitor>, SocketAddr);

/// The listener (module doc). Dropping it closes the socket and the open
/// handshakes.
pub struct TlsListener {
    port: Shared,
    addr: SocketAddr,
    guard: Arc<DanteGuard>,
    acceptor: TlsAcceptor,
    handshakes: JoinSet<Option<Connection>>,
    limit: Duration,
    most: usize,
}

impl TlsListener {
    /// `port` was opened at `addr`.
    pub fn new(
        port: Shared,
        addr: SocketAddr,
        guard: Arc<DanteGuard>,
        acceptor: TlsAcceptor,
    ) -> Self {
        Self::with_limits(port, addr, guard, acceptor, HANDSHAKE_LIMIT, MAX_HANDSHAKES)
    }

    /// With other bounds (tests).
    pub(crate) fn with_limits(
        port: Shared,
        addr: SocketAddr,
        guard: Arc<DanteGuard>,
        acceptor: TlsAcceptor,
        limit: Duration,
        most: usize,
    ) -> Self {
        Self {
            port,
            addr,
            guard,
            acceptor,
            handshakes: JoinSet::new(),
            limit,
            most,
        }
    }
}

/// One handshake, `None` when the guard refuses it, when it failed or took
/// longer than `limit`.
async fn handshake(
    guard: Arc<DanteGuard>,
    acceptor: TlsAcceptor,
    visit: Visit,
    limit: Duration,
) -> Option<Connection> {
    let peer = visit.from;
    // The port asked the guard already, by the addresses last read: on an address that is new
    // since then they are read again here, as on `:8920`.
    let read = crate::mdns::interfaces;
    if guard.judge(Side::Https, Ok(visit.to), peer, read).await {
        return None;
    }
    match tokio::time::timeout(limit, acceptor.accept(visit.stream)).await {
        Ok(Ok(stream)) => Some((stream, peer)),
        Ok(Err(e)) => {
            debug!(%peer, %e, "https: a TLS handshake failed");
            None
        }
        Err(_) => {
            debug!(%peer, ?limit, "https: a TLS handshake took too long");
            None
        }
    }
}

impl Listener for TlsListener {
    type Io = TlsStream<Visitor>;
    type Addr = SocketAddr;

    /// Cancel safe, as `axum::serve` needs it: the handshakes live in `self`.
    async fn accept(&mut self) -> Connection {
        loop {
            tokio::select! {
                visit = self.port.accept(), if self.handshakes.len() < self.most => {
                    let (guard, acceptor) = (self.guard.clone(), self.acceptor.clone());
                    self.handshakes
                        .spawn(handshake(guard, acceptor, visit, self.limit));
                }
                Some(done) = self.handshakes.join_next() => {
                    if let Ok(Some(connection)) = done {
                        return connection;
                    }
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        Ok(self.addr)
    }
}

#[cfg(test)]
#[path = "listener_tests.rs"]
mod tests;
