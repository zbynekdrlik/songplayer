//! #404: what the node's HTTPS does now, for `web_tls` on
//! `GET /api/v1/status` (`sp_core::web_tls::WebTlsStatus`): the port's task
//! and wstack (the certificate) write it, the status route copies it out.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use sp_core::web_tls::{WebTlsState, WebTlsStatus};
use wstack_https::Https;

/// What wstack tells as the error while no token is stored.
pub const NO_TOKEN: &str = "no Cloudflare token (acme_cf_token) to get a certificate with";

/// `name` is `None` while HTTPS is off.
#[derive(Debug, Default)]
struct Inner {
    name: Option<String>,
    bound: Option<SocketAddr>,
    bind_error: Option<String>,
    /// The end of the served certificate's validity.
    not_after: Option<i64>,
    /// Why there is no (new) certificate, or why it is not stored.
    error: Option<String>,
    /// Which `keep` is the present one ([`WebTls::keeping`]).
    keep: u64,
}

impl Inner {
    fn state(&self) -> WebTlsState {
        if self.name.is_none() {
            return WebTlsState::Off;
        }
        match (self.not_after, self.bound, self.error.as_deref()) {
            (Some(_), Some(_), None) => WebTlsState::Serving,
            (Some(_), Some(_), Some(_)) => WebTlsState::ServingRenewalFailed,
            (None, _, Some(NO_TOKEN)) => WebTlsState::NoToken,
            _ => WebTlsState::Waiting,
        }
    }
}

/// The state (module doc).
#[derive(Debug, Default)]
pub struct WebTls(Mutex<Inner>);

impl WebTls {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// HTTPS starts for `name`, or is off (`None`): nothing known yet.
    pub fn begin(&self, name: Option<&str>) {
        let mut inner = self.inner();
        *inner = Inner {
            name: name.map(str::to_string),
            // An ended `keep` can still tell something: it counts for nothing.
            keep: inner.keep + 1,
            ..Inner::default()
        };
    }

    /// A certificate is kept anew: the number with which that `keep` tells.
    pub fn keeping(&self) -> u64 {
        let mut inner = self.inner();
        inner.keep += 1;
        inner.keep
    }

    /// What the `keep` of this number tells; an earlier one is not heard.
    pub fn told(&self, keep: u64, https: Https) {
        let mut inner = self.inner();
        if inner.keep != keep {
            return;
        }
        inner.not_after = https.until.and_then(|until| i64::try_from(until).ok());
        inner.error = https.error;
    }

    /// Why no certificate is kept yet.
    pub fn not_kept(&self, why: String) {
        self.inner().error = Some(why);
    }

    /// Visitors get in at `addr`.
    pub fn bound(&self, addr: SocketAddr) {
        let mut inner = self.inner();
        inner.bound = Some(addr);
        inner.bind_error = None;
    }

    /// The port is closed again.
    pub fn unbound(&self) {
        self.inner().bound = None;
    }

    /// Where the port is open.
    pub fn bound_addr(&self) -> Option<SocketAddr> {
        self.inner().bound
    }

    /// Nobody gets in at the port: whether the reason is a new one.
    pub fn bind_failed(&self, why: String) -> bool {
        let mut inner = self.inner();
        let new = inner.bind_error.as_ref() != Some(&why);
        inner.bind_error = Some(why);
        inner.bound = None;
        new
    }

    /// `web_tls` on the status.
    pub fn status(&self) -> WebTlsStatus {
        let inner = self.inner();
        WebTlsStatus {
            name: inner.name.clone(),
            state: inner.state(),
            listening: inner.bound.is_some(),
            not_after: inner.not_after,
            last_error: inner.bind_error.clone().or_else(|| inner.error.clone()),
        }
    }
}

/// The process's one state (off until `web_tls::start` read the settings).
pub fn global() -> &'static Arc<WebTls> {
    static STATE: OnceLock<Arc<WebTls>> = OnceLock::new();
    STATE.get_or_init(Arc::default)
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
