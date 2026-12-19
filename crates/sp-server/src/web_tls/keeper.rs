//! #404: keeps the certificate of the node's name served: the stored one from
//! the start, a new one when there is none or less than 30 days are left
//! (looked at every [`CHECK_EVERY`]). A failed attempt is a WARN and a state
//! on the status, tried again after [`Backoff::failed`]'s wait (1 min doubling
//! to 6 h; 5 min while there is no token), or at once when the token changes;
//! the old certificate is served meanwhile. Nothing here ever ends the
//! listener.
//!
//! A new certificate that is ITSELF due (the PC's clock runs months ahead, or
//! the CA gives short ones) is a failure too, but never asked for again soon:
//! each try costs one of the CA's few certificates a week, so the next comes
//! after a day, doubling to a week ([`Failure::StillDue`]). Looked at every
//! [`CHECK_EVERY`] all the same: once the clock is right it is over.
//!
//! A certificate that cannot be stored (a full disk) is served all the same,
//! with the reason on the status, and stored as soon as it can be (tried after
//! 1 min doubling to 6 h); the stored pair is untouched until then.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use super::acme::{Acme, stopped};
use super::cert::{CertInfo, Pem, ServedCert};
use super::state::{Failure, WebTls};

/// How often a kept certificate is looked at again.
pub const CHECK_EVERY: Duration = Duration::from_secs(12 * 60 * 60);
/// The wait after a first failed attempt.
pub const FIRST_RETRY: Duration = Duration::from_secs(60);
/// The longest wait between two failed attempts.
pub const MAX_RETRY: Duration = Duration::from_secs(6 * 60 * 60);
/// The wait while no token is stored.
pub const NO_TOKEN_RETRY: Duration = Duration::from_secs(5 * 60);
/// The wait after a first certificate that was itself due: with its doubling
/// at most three orders in a week (Let's Encrypt gives five of one name).
pub const FIRST_REORDER: Duration = Duration::from_secs(24 * 60 * 60);
/// The longest wait between two such orders.
pub const MAX_REORDER: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The wait after `times` in a row: `first` doubling, at most `most`.
fn doubling(first: Duration, most: Duration, times: u32) -> Duration {
    let doublings = times.saturating_sub(1).min(16);
    first.saturating_mul(1 << doublings).min(most)
}

/// The wait after `failures` failed tries in a row: [`FIRST_RETRY`] doubling,
/// at most [`MAX_RETRY`].
pub fn retry_delay(failures: u32) -> Duration {
    doubling(FIRST_RETRY, MAX_RETRY, failures)
}

/// What failed in a row so far.
#[derive(Debug, Default)]
pub struct Backoff {
    failures: u32,
    still_due: u32,
}

impl Backoff {
    /// One more failed, because of `failure`: the wait before the next.
    pub fn failed(&mut self, failure: &Failure) -> Duration {
        if let Failure::StillDue(_) = failure {
            self.failures = 0;
            self.still_due = self.still_due.saturating_add(1);
            return doubling(FIRST_REORDER, MAX_REORDER, self.still_due);
        }
        self.failures = self.failures.saturating_add(1);
        match failure {
            Failure::NoToken => NO_TOKEN_RETRY,
            _ => retry_delay(self.failures),
        }
    }

    /// A good certificate is served, or a new token may end what failed.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Whether a new certificate is needed at `now`: none is served, or the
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
        Failure::Attempt(_) | Failure::StillDue(_) => true,
    }
}

/// The PC's clock, Unix seconds (a test's own where it must be wrong).
pub type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// The real one.
pub fn system_clock() -> Clock {
    Box::new(|| chrono::Utc::now().timestamp())
}

/// A served certificate that is not stored yet.
struct Unsaved {
    pem: Pem,
    failures: u32,
    /// When it is tried again.
    next: Instant,
}

/// One name's keeper.
pub struct Keeper {
    pub acme: Acme,
    pub served: Arc<ServedCert>,
    pub state: Arc<WebTls>,
    /// `acme_cf_token` as the settings hold it now.
    pub token: watch::Receiver<Option<String>>,
    pub stop: watch::Receiver<bool>,
    pub clock: Clock,
}

impl Keeper {
    /// Serves the stored certificate, if there is a usable one. An unusable
    /// one is a WARN: a new one is asked for.
    async fn serve_stored(&self) -> Option<CertInfo> {
        let acme = &self.acme;
        let served = acme.store.load(&acme.name).await.and_then(|stored| {
            stored
                .map(|pem| self.served.set(&pem).map(|()| pem.info))
                .transpose()
        });
        match served {
            Ok(info) => {
                if let Some(info) = &info {
                    info!(name = %acme.name, not_after = info.not_after, "https: serving the stored certificate");
                    self.state.serving(info.not_after);
                }
                info
            }
            Err(why) => {
                warn!(name = %acme.name, "https: the stored certificate is not served: {why}");
                None
            }
        }
    }

    /// One attempt: the new certificate, served from now on.
    async fn obtain(&mut self) -> Result<Pem, Failure> {
        let token = self.token.borrow_and_update().clone();
        let token = token.ok_or(Failure::NoToken)?;
        let acme = &self.acme;
        info!(name = %acme.name, directory = %acme.directory, "https: asking for a certificate");
        let pem = acme
            .issue(&token, &mut self.stop)
            .await
            .map_err(Failure::Attempt)?;
        self.served.set(&pem).map_err(Failure::Attempt)?;
        info!(name = %acme.name, not_after = pem.info.not_after, "https: serving a new certificate");
        Ok(pem)
    }

    /// Stores the served `pem` after `failures` failed tries in a row; one
    /// that still cannot be stored comes back, with the time of its next try.
    async fn store(&self, pem: Pem, failures: u32) -> Option<Unsaved> {
        let error = self.acme.store.save(&pem).await.err();
        let why = error.map(|e| format!("the certificate could not be stored: {e}"));
        self.state.stored(why.clone());
        let why = why?;
        let failures = failures.saturating_add(1);
        let wait = retry_delay(failures);
        warn!(name = %self.acme.name, retry_s = wait.as_secs(), "https: {why}");
        Some(Unsaved {
            pem,
            failures,
            next: Instant::now() + wait,
        })
    }

    /// Keeps the certificate until the stop (module doc).
    pub async fn run(mut self) {
        let mut served = self.serve_stored().await;
        let mut backoff = Backoff::default();
        let mut next_order = Instant::now();
        let mut unsaved: Option<Unsaved> = None;
        loop {
            let due = obtains(served.as_ref(), (self.clock)());
            if !due {
                backoff.reset();
                self.state.settled();
                next_order = Instant::now();
            } else if Instant::now() >= next_order {
                let failure = match self.obtain().await {
                    Ok(pem) => {
                        let info = pem.info.clone();
                        // The status says "serving" once the save was tried.
                        unsaved = self.store(pem, 0).await;
                        self.state.serving(info.not_after);
                        let now = (self.clock)();
                        let still_due = info
                            .renewal_due(now)
                            .then(|| Failure::StillDue(info.days_left(now)));
                        served = Some(info);
                        still_due
                    }
                    Err(_) if *self.stop.borrow() => return,
                    Err(failure) => Some(failure),
                };
                let Some(failure) = failure else { continue };
                let wait = backoff.failed(&failure);
                next_order = Instant::now() + wait;
                self.report(failure, wait);
            }
            if let Some(again) = unsaved.take_if(|u| Instant::now() >= u.next) {
                unsaved = self.store(again.pem, again.failures).await;
            }
            let mut wake = Instant::now() + CHECK_EVERY;
            if due {
                wake = wake.min(next_order);
            }
            if let Some(unsaved) = &unsaved {
                wake = wake.min(unsaved.next);
            }
            tokio::select! {
                () = stopped(&mut self.stop) => return,
                changed = self.token.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    backoff.reset();
                    next_order = Instant::now();
                }
                () = tokio::time::sleep_until(wake) => {}
            }
        }
    }

    /// A failed attempt on the status and in the log ([`warns`]).
    fn report(&self, failure: Failure, wait: Duration) {
        let (name, retry_s) = (&self.acme.name, wait.as_secs());
        let why = failure.to_string();
        let next = (self.clock)() + retry_s as i64;
        let new = self.state.failed(failure.clone(), next);
        if warns(&failure, new) {
            warn!(%name, retry_s, "https: no good new certificate: {why}");
        } else {
            debug!(%name, retry_s, "https: still no certificate: {why}");
        }
    }
}

#[cfg(test)]
#[path = "keeper_tests.rs"]
mod tests;
