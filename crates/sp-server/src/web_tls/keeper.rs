//! #404: keeps the certificate of the node's name served: the stored one from
//! the start, a new one when there is none or less than 30 days are left
//! (looked at every [`CHECK_EVERY`]). A failed attempt is a WARN and a state
//! on the status, tried again after [`next_attempt`] (1 min doubling to 6 h;
//! 5 min while there is no token), or at once when the token changes; the old
//! certificate is served meanwhile. Nothing here ever ends the listener.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tracing::{debug, info, warn};

use super::acme::{Acme, stopped};
use super::cert::{CertInfo, ServedCert};
use super::state::{Failure, WebTls};

/// How often a kept certificate is looked at again.
pub const CHECK_EVERY: Duration = Duration::from_secs(12 * 60 * 60);
/// The wait after a first failed attempt.
pub const FIRST_RETRY: Duration = Duration::from_secs(60);
/// The longest wait between two failed attempts.
pub const MAX_RETRY: Duration = Duration::from_secs(6 * 60 * 60);
/// The wait while no token is stored.
pub const NO_TOKEN_RETRY: Duration = Duration::from_secs(5 * 60);

/// The wait before the next attempt after `failures` failed ones in a row:
/// [`FIRST_RETRY`] doubling, at most [`MAX_RETRY`].
pub fn retry_delay(failures: u32) -> Duration {
    let doublings = failures.saturating_sub(1).min(16);
    FIRST_RETRY.saturating_mul(1 << doublings).min(MAX_RETRY)
}

/// The wait before the next attempt after `failures` failed ones in a row,
/// the last because of `failure`.
pub fn next_attempt(failure: &Failure, failures: u32) -> Duration {
    match failure {
        Failure::NoToken => NO_TOKEN_RETRY,
        Failure::Attempt(_) => retry_delay(failures),
    }
}

/// The failed attempts in a row.
#[derive(Debug, Default)]
pub struct Backoff {
    failures: u32,
}

impl Backoff {
    /// One more failed, because of `failure`: the wait before the next.
    pub fn failed(&mut self, failure: &Failure) -> Duration {
        self.failures = self.failures.saturating_add(1);
        next_attempt(failure, self.failures)
    }

    /// A certificate came, or a new token may end what failed.
    pub fn reset(&mut self) {
        self.failures = 0;
    }
}

/// Whether a new certificate is asked for at `now`: none is served, or the
/// served one is due.
pub fn obtains(served: Option<&CertInfo>, now: i64) -> bool {
    served.is_none_or(|cert| cert.renewal_due(now))
}

/// Whether a failure is a WARN: always, except the missing token again (it is
/// looked for every 5 min; the first one was a WARN and the status keeps
/// showing it). `new`: not the reason of the attempt before.
pub fn warns(failure: &Failure, new: bool) -> bool {
    match failure {
        Failure::NoToken => new,
        Failure::Attempt(_) => true,
    }
}

/// Unix seconds.
fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// One name's keeper.
pub struct Keeper {
    pub acme: Acme,
    pub served: Arc<ServedCert>,
    pub state: Arc<WebTls>,
    /// `acme_cf_token` as the settings hold it now.
    pub token: watch::Receiver<Option<String>>,
    pub stop: watch::Receiver<bool>,
}

impl Keeper {
    /// Serves the stored certificate, if there is a usable one. An unusable
    /// one is a WARN: a new one is asked for.
    fn serve_stored(&self) -> Option<CertInfo> {
        let acme = &self.acme;
        let served = acme.store.load(&acme.name).and_then(|stored| {
            stored
                .map(|pem| self.served.set(&pem).map(|()| pem.info))
                .transpose()
        });
        match served {
            Ok(info) => {
                if let Some(info) = &info {
                    info!(name = %acme.name, not_after = info.not_after, "https: serving the stored certificate");
                    self.state.serving(info.not_after, None);
                }
                info
            }
            Err(why) => {
                warn!(name = %acme.name, "https: the stored certificate is not served: {why}");
                None
            }
        }
    }

    /// One attempt: the new certificate is served, then stored (one that
    /// cannot be stored is served all the same, with the reason on the
    /// status: asking for it again would only meet the CA's rate limit).
    async fn obtain(&mut self) -> Result<CertInfo, Failure> {
        let token = self.token.borrow_and_update().clone();
        let token = token.ok_or(Failure::NoToken)?;
        let acme = &self.acme;
        info!(name = %acme.name, directory = %acme.directory, "https: asking for a certificate");
        let pem = acme
            .issue(&token, &mut self.stop)
            .await
            .map_err(Failure::Attempt)?;
        self.served.set(&pem).map_err(Failure::Attempt)?;
        let store_error = acme.store.save(&pem).err().map(|e| {
            let why = format!("the certificate could not be stored: {e}");
            warn!(name = %acme.name, "https: {why}");
            why
        });
        info!(name = %acme.name, not_after = pem.info.not_after, "https: serving a new certificate");
        self.state.serving(pem.info.not_after, store_error);
        Ok(pem.info)
    }

    /// Keeps the certificate until the stop (module doc).
    pub async fn run(mut self) {
        let mut served = self.serve_stored();
        let mut backoff = Backoff::default();
        loop {
            let mut wait = CHECK_EVERY;
            if obtains(served.as_ref(), now_secs()) {
                match self.obtain().await {
                    Ok(info) => {
                        served = Some(info);
                        backoff.reset();
                    }
                    Err(_) if *self.stop.borrow() => return,
                    Err(failure) => {
                        wait = backoff.failed(&failure);
                        self.report(failure, wait);
                    }
                }
            }
            tokio::select! {
                () = stopped(&mut self.stop) => return,
                changed = self.token.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    backoff.reset();
                }
                () = tokio::time::sleep(wait) => {}
            }
        }
    }

    /// A failed attempt on the status and in the log ([`warns`]).
    fn report(&self, failure: Failure, wait: Duration) {
        let (name, retry_s) = (&self.acme.name, wait.as_secs());
        let why = failure.to_string();
        let next = now_secs() + retry_s as i64;
        let new = self.state.failed(failure.clone(), next);
        if warns(&failure, new) {
            warn!(%name, retry_s, "https: no new certificate: {why}");
        } else {
            debug!(%name, retry_s, "https: still no certificate: {why}");
        }
    }
}

#[cfg(test)]
#[path = "keeper_tests.rs"]
mod tests;
