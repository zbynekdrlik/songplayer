//! #404: what the node's HTTPS does now, for `web_tls` on
//! `GET /api/v1/status` (`sp_core::web_tls::WebTlsStatus`): the listener and
//! the certificate keeper write it, the status route copies it out.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use sp_core::web_tls::{WebTlsState, WebTlsStatus};

/// Why there is no (new) certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// No `acme_cf_token` is stored: nothing is asked of anyone.
    NoToken,
    /// The attempt failed (the reason).
    Attempt(String),
    /// The CA gave a certificate that is itself due for renewal, with this
    /// many days left by this PC's clock.
    StillDue(i64),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::NoToken => {
                f.write_str("no Cloudflare token (acme_cf_token) to get a certificate with")
            }
            Failure::Attempt(why) => f.write_str(why),
            Failure::StillDue(days) => write!(
                f,
                "the new certificate is itself due for renewal ({days} days left by this PC's clock): is the clock right?"
            ),
        }
    }
}

/// `name` is `None` while HTTPS is off.
#[derive(Debug, Default)]
struct Inner {
    name: Option<String>,
    bound: Option<SocketAddr>,
    bind_error: Option<String>,
    /// The end of the served certificate's validity.
    not_after: Option<i64>,
    failure: Option<Failure>,
    next_attempt: Option<i64>,
    /// What is wrong with the store while a certificate is served.
    store_error: Option<String>,
}

impl Inner {
    fn state(&self) -> WebTlsState {
        if self.name.is_none() {
            return WebTlsState::Off;
        }
        match (self.not_after, self.bound, &self.failure) {
            (Some(_), Some(_), None) => WebTlsState::Serving,
            (Some(_), Some(_), Some(_)) => WebTlsState::ServingRenewalFailed,
            (None, _, Some(Failure::NoToken)) => WebTlsState::NoToken,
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
        *self.inner() = Inner {
            name: name.map(str::to_string),
            ..Inner::default()
        };
    }

    /// The port is open at `addr`.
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

    /// The port could not be opened: whether the reason is a new one.
    pub fn bind_failed(&self, why: String) -> bool {
        let mut inner = self.inner();
        let new = inner.bind_error.as_ref() != Some(&why);
        inner.bind_error = Some(why);
        new
    }

    /// A certificate valid until `not_after` is served.
    pub fn serving(&self, not_after: i64) {
        self.inner().not_after = Some(not_after);
        self.settled();
    }

    /// No new certificate is needed: an earlier failure is over.
    pub fn settled(&self) {
        let mut inner = self.inner();
        inner.failure = None;
        inner.next_attempt = None;
    }

    /// Why the served certificate is not stored (`None`: it is).
    pub fn stored(&self, error: Option<String>) {
        self.inner().store_error = error;
    }

    /// No (new) certificate; the next attempt is at `next` (Unix seconds).
    /// Whether the reason is a new one.
    pub fn failed(&self, failure: Failure, next: i64) -> bool {
        let mut inner = self.inner();
        let new = inner.failure.as_ref() != Some(&failure);
        inner.failure = Some(failure);
        inner.next_attempt = Some(next);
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
            last_error: inner
                .bind_error
                .clone()
                .or_else(|| inner.failure.as_ref().map(Failure::to_string))
                .or_else(|| inner.store_error.clone()),
            next_attempt: inner.next_attempt,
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
