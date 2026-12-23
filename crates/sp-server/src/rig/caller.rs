//! #405: who called, for the log line of an applied change. The two
//! listeners (`:8920` behind the Dante guard, this node's TLS on `:443`)
//! hand each connection's address to the router
//! (`into_make_service_with_connect_info::<Caller>`).

use std::net::SocketAddr;

use axum::extract::connect_info::Connected;
use axum::serve::IncomingStream;

use crate::dante_guard::GuardedListener;
use crate::web_tls::listener::TlsListener;

/// The address a request's connection came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caller(pub SocketAddr);

impl Connected<IncomingStream<'_, GuardedListener>> for Caller {
    fn connect_info(stream: IncomingStream<'_, GuardedListener>) -> Self {
        Self(*stream.remote_addr())
    }
}

impl Connected<IncomingStream<'_, TlsListener>> for Caller {
    fn connect_info(stream: IncomingStream<'_, TlsListener>) -> Self {
        Self(*stream.remote_addr())
    }
}

/// The caller as the log names it.
pub fn shown(caller: Option<Caller>) -> String {
    caller.map_or_else(
        || "unknown".to_string(),
        |Caller(addr)| addr.ip().to_string(),
    )
}
