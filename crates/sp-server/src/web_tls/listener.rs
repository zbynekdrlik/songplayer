//! #404: the TLS listener: an `axum::serve::Listener` over the Dante guard's
//! (#255: a connection that arrived on the Dante network is dropped unread
//! here too), so the same router is served by the same `axum::serve` as
//! `:8920`.
//!
//! `accept` hands out finished handshakes only. Each handshake runs on a task
//! of its own, so a client that stalls in one holds up nobody: it is dropped
//! after [`HANDSHAKE_LIMIT`]. At most [`MAX_HANDSHAKES`] are open at once;
//! further connections wait in the socket's backlog until one ends. A failed
//! handshake (a port scan, a client that refuses the certificate) is a debug
//! line.

use std::net::SocketAddr;
use std::time::Duration;

use axum::serve::Listener;
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;
use tracing::debug;

use crate::dante_guard::GuardedListener;

/// The longest a handshake may take.
pub const HANDSHAKE_LIMIT: Duration = Duration::from_secs(10);
/// The most handshakes open at once.
pub const MAX_HANDSHAKES: usize = 64;

type Connection = (TlsStream<TcpStream>, SocketAddr);

/// The listener (module doc). Dropping it closes the socket and the open
/// handshakes.
pub struct TlsListener {
    inner: GuardedListener,
    acceptor: TlsAcceptor,
    handshakes: JoinSet<Option<Connection>>,
    limit: Duration,
    most: usize,
}

impl TlsListener {
    pub fn new(inner: GuardedListener, acceptor: TlsAcceptor) -> Self {
        Self::with_limits(inner, acceptor, HANDSHAKE_LIMIT, MAX_HANDSHAKES)
    }

    /// With other bounds (tests).
    pub(crate) fn with_limits(
        inner: GuardedListener,
        acceptor: TlsAcceptor,
        limit: Duration,
        most: usize,
    ) -> Self {
        Self {
            inner,
            acceptor,
            handshakes: JoinSet::new(),
            limit,
            most,
        }
    }
}

/// One handshake, `None` when it failed or took longer than `limit`.
async fn handshake(
    acceptor: TlsAcceptor,
    tcp: TcpStream,
    peer: SocketAddr,
    limit: Duration,
) -> Option<Connection> {
    match tokio::time::timeout(limit, acceptor.accept(tcp)).await {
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
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    /// Cancel safe, as `axum::serve` needs it: the handshakes live in `self`.
    async fn accept(&mut self) -> Connection {
        loop {
            tokio::select! {
                (tcp, peer) = self.inner.accept(), if self.handshakes.len() < self.most => {
                    self.handshakes
                        .spawn(handshake(self.acceptor.clone(), tcp, peer, self.limit));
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
        self.inner.local_addr()
    }
}

#[cfg(test)]
#[path = "listener_tests.rs"]
mod tests;
