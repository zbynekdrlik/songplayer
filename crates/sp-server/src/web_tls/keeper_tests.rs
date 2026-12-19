use std::sync::atomic::{AtomicI64, Ordering};

use sp_core::web_tls::{WebTlsState, WebTlsStatus};

use super::*;
use crate::web_tls::acme::double::SharedCa;
use crate::web_tls::acme::tests::{cf_token, doubles};
use crate::web_tls::test_certs::{DAY, TestCa, now};

const NAME: &str = "sp.example.org";

fn min(m: u64) -> Duration {
    Duration::from_secs(60 * m)
}

#[test]
fn failed_attempts_are_retried_after_a_minute_doubling_to_six_hours() {
    assert_eq!(retry_delay(0), min(1));
    assert_eq!(retry_delay(1), min(1));
    assert_eq!(retry_delay(2), min(2));
    assert_eq!(retry_delay(3), min(4));
    assert_eq!(retry_delay(9), min(256));
    assert_eq!(retry_delay(10), min(360));
    assert_eq!(retry_delay(u32::MAX), min(360));
    assert_eq!(CHECK_EVERY, min(720));
}

#[test]
fn the_waits_grow_with_each_failure_in_a_row_and_start_over_after_a_reset() {
    let failed = Failure::Attempt("HTTP 500".into());
    let mut backoff = Backoff::default();
    assert_eq!(backoff.failed(&failed), min(1));
    assert_eq!(backoff.failed(&failed), min(2));
    // A missing token is looked for every 5 minutes, however often.
    assert_eq!(backoff.failed(&Failure::NoToken), min(5));
    assert_eq!(backoff.failed(&failed), min(8));
    backoff.reset();
    assert_eq!(backoff.failed(&failed), min(1));
}

#[test]
fn a_certificate_that_is_itself_due_is_not_asked_for_again_soon() {
    let day = 24 * 60;
    let still_due = Failure::StillDue(29);
    let mut backoff = Backoff::default();
    assert_eq!(backoff.failed(&still_due), min(day));
    // A failed attempt between them has its own count.
    assert_eq!(backoff.failed(&Failure::Attempt("x".into())), min(1));
    assert_eq!(backoff.failed(&Failure::Attempt("x".into())), min(2));
    assert_eq!(backoff.failed(&still_due), min(2 * day));
    assert_eq!(backoff.failed(&Failure::Attempt("x".into())), min(1));
    assert_eq!(backoff.failed(&still_due), min(4 * day));
    assert_eq!(backoff.failed(&still_due), min(7 * day));
    assert_eq!(backoff.failed(&still_due), min(7 * day));
    backoff.reset();
    assert_eq!(backoff.failed(&still_due), min(day));
}

#[test]
fn a_missing_token_is_warned_of_once_a_failed_attempt_each_time() {
    let failed = Failure::Attempt("HTTP 500".into());
    assert!(warns(&failed, true));
    assert!(warns(&failed, false));
    assert!(warns(&Failure::NoToken, true));
    assert!(!warns(&Failure::NoToken, false));
    assert!(warns(&Failure::StillDue(29), false));
}

#[test]
fn a_certificate_is_kept_until_less_than_thirty_days_are_left() {
    let now = 1_000_000_000;
    let cert = |days: i64| CertInfo {
        names: vec![NAME.into()],
        not_after: now + days * DAY,
    };
    assert!(!obtains(Some(&cert(60)), now));
    assert!(!obtains(Some(&cert(30)), now));
    assert!(obtains(Some(&cert(29)), now));
    assert!(obtains(Some(&cert(-1)), now));
    assert!(obtains(None, now));
}

/// A keeper's parts on the doubles, its task and what ends it.
struct Rig {
    served: Arc<ServedCert>,
    state: Arc<WebTls>,
    /// How far the keeper's clock is ahead (seconds).
    ahead: Arc<AtomicI64>,
    stop: watch::Sender<bool>,
    _token: watch::Sender<Option<String>>,
    task: tokio::task::JoinHandle<()>,
}

fn start(acme: Acme, token: Option<String>) -> Rig {
    let (served, state) = (Arc::new(ServedCert::default()), Arc::new(WebTls::default()));
    state.begin(Some(NAME));
    state.bound("127.0.0.1:443".parse().unwrap());
    let ahead = Arc::new(AtomicI64::new(0));
    let (stop, stop_rx) = watch::channel(false);
    let (_token, token_rx) = watch::channel(token);
    let keeper = Keeper {
        acme,
        served: served.clone(),
        state: state.clone(),
        token: token_rx,
        stop: stop_rx,
        clock: {
            let (real, ahead) = (system_clock(), ahead.clone());
            Box::new(move || real() + ahead.load(Ordering::SeqCst))
        },
    };
    Rig {
        served,
        state,
        ahead,
        stop,
        _token,
        task: tokio::spawn(keeper.run()),
    }
}

impl Rig {
    async fn until(&self, what: &str, holds: impl Fn(&WebTlsStatus) -> bool) -> WebTlsStatus {
        for _ in 0..1000 {
            let status = self.state.status();
            if holds(&status) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never {what}: {:?}", self.state.status());
    }

    /// The keeper's waits go by: `by` at once on the tokio clock, then real
    /// time again (its requests run on real sockets). The keeper must be in
    /// its wait, or about to: a request in flight would meet its time limit.
    async fn pass(&self, by: Duration) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        tokio::time::pause();
        tokio::time::advance(by).await;
        tokio::time::resume();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    async fn end(self) {
        self.stop.send(true).unwrap();
        let ended = tokio::time::timeout(Duration::from_secs(10), self.task).await;
        ended.expect("the keeper ends at its stop").unwrap();
    }
}

fn orders(ca: &SharedCa) -> usize {
    let ca = ca.lock().unwrap();
    let orders = ca.requests.iter().filter(|r| *r == "POST /new-order");
    orders.count()
}

#[tokio::test]
async fn a_good_stored_certificate_is_served_and_nobody_is_asked() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    let stored = TestCa::make().pair(NAME, 31);
    acme.store.save(&stored).await.unwrap();
    let rig = start(acme, Some(cf_token()));
    rig.until("served", |s| s.not_after == Some(stored.info.not_after))
        .await;
    rig.pass(CHECK_EVERY + min(1)).await;
    let status = rig.state.status();
    assert_eq!(status.state, WebTlsState::Serving);
    assert_eq!(status.last_error, None);
    assert!(cf_api.lock().unwrap().calls.is_empty());
    assert!(ca.lock().unwrap().requests.is_empty());
    // Two days later it is due, and the next look renews it.
    rig.ahead.store(2 * DAY, Ordering::SeqCst);
    rig.pass(CHECK_EVERY + min(1)).await;
    rig.until("renewed", |s| s.not_after > Some(stored.info.not_after))
        .await;
    rig.end().await;
}

/// The renewal cannot be stored: it is served all the same, the old pair stays
/// in its file, and the new one is stored once that works again, with no
/// second order.
#[tokio::test]
async fn an_unstored_certificate_is_served_and_stored_as_soon_as_it_can_be() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, _cf_api, ca) = doubles(dir.path(), NAME).await;
    let store = acme.store.clone();
    let old = TestCa::make().pair(NAME, 10);
    store.save(&old).await.unwrap();
    let blocker = store.cert_path().with_extension("new");
    std::fs::create_dir(&blocker).unwrap();
    let rig = start(acme, Some(cf_token()));
    let status = rig
        .until("not stored", |s| {
            s.last_error
                .as_deref()
                .is_some_and(|e| e.starts_with("the certificate could not be stored: "))
        })
        .await;
    assert!(status.not_after.unwrap() > now() + 80 * DAY);
    assert_eq!(status.state, WebTlsState::Serving);
    assert!(format!("{:?}", rig.served).contains("Some"), "it is served");
    assert_eq!(store.load(NAME).await, Ok(Some(old.clone())));
    // Still blocked after a minute: tried, still reported, the old pair whole.
    rig.pass(min(1)).await;
    assert!(rig.state.status().last_error.is_some());
    assert_eq!(store.load(NAME).await, Ok(Some(old)));
    std::fs::remove_dir(&blocker).unwrap();
    // The second wait is two minutes.
    rig.pass(min(1)).await;
    assert!(rig.state.status().last_error.is_some(), "not yet");
    rig.pass(min(1)).await;
    rig.until("stored", |s| s.last_error.is_none()).await;
    let stored = store.load(NAME).await.unwrap().unwrap();
    assert_eq!(Some(stored.info.not_after), status.not_after);
    assert_eq!(orders(&ca), 1, "never asked for twice");
    rig.end().await;
}

#[tokio::test]
async fn a_failure_names_its_reason_and_is_tried_again_after_its_minute() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, _cf_api, ca) = doubles(dir.path(), NAME).await;
    ca.lock().unwrap().rate_limited = true;
    let rig = start(acme, Some(cf_token()));
    let status = rig.until("failed", |s| s.last_error.is_some()).await;
    assert_eq!(status.state, WebTlsState::Waiting);
    assert!(status.last_error.unwrap().contains("rateLimited"));
    let wait = status.next_attempt.unwrap() - now();
    assert!((50..=60).contains(&wait), "{wait}");
    ca.lock().unwrap().rate_limited = false;
    rig.pass(Duration::from_secs(50)).await;
    assert_eq!(orders(&ca), 1, "not before its minute");
    rig.pass(Duration::from_secs(10)).await;
    let status = rig.until("served", |s| s.not_after.is_some()).await;
    assert_eq!((status.last_error, status.next_attempt), (None, None));
    rig.end().await;
}

/// Let's Encrypt looks at the DNS record after it answered the challenge; its
/// reason must still reach the operator.
#[tokio::test]
async fn the_cas_late_reason_reaches_the_status() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, _cf_api, ca) = doubles(dir.path(), NAME).await;
    ca.lock().unwrap().validate_later = true;
    ca.lock().unwrap().refuse_challenges = true;
    let rig = start(acme, Some(cf_token()));
    let status = rig.until("failed", |s| s.last_error.is_some()).await;
    let error = status.last_error.unwrap();
    assert!(
        error.contains("no TXT record with the key authorization"),
        "{error}"
    );
    rig.end().await;
}

/// The PC's clock runs 61 days ahead: every new 90-day certificate looks due
/// at once. It must not be asked for twice a day for ever (Let's Encrypt gives
/// five a week), and it is over once the clock is right.
#[tokio::test]
async fn a_new_certificate_that_is_itself_due_is_a_failure_not_a_loop() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, _cf_api, ca) = doubles(dir.path(), NAME).await;
    let file = acme.store.cert_path();
    let rig = start(acme, Some(cf_token()));
    rig.until("stored", |_| file.is_file()).await;
    assert_eq!(rig.state.status().last_error, None, "a right clock");
    assert_eq!(orders(&ca), 1);

    let ahead = 61 * DAY + 3_600;
    rig.ahead.store(ahead, Ordering::SeqCst);
    rig.pass(CHECK_EVERY).await;
    let status = rig.until("still due", |s| s.last_error.is_some()).await;
    assert_eq!(status.state, WebTlsState::ServingRenewalFailed);
    let error = status.last_error.unwrap();
    assert!(
        error.starts_with(
            "the new certificate is itself due for renewal (28 days left by this PC's clock)"
        ),
        "{error}"
    );
    let first = status.next_attempt;
    let wait = first.unwrap() - (now() + ahead);
    assert!((DAY - 10..=DAY).contains(&wait), "{wait}");
    assert_eq!(orders(&ca), 2);
    // Looked at every 12 hours, asked for again after a day, then after two.
    rig.pass(CHECK_EVERY).await;
    assert_eq!(orders(&ca), 2, "half a day");
    rig.pass(CHECK_EVERY).await;
    rig.until("asked again", |s| s.next_attempt > first).await;
    assert_eq!(orders(&ca), 3);
    for _ in 0..3 {
        rig.pass(CHECK_EVERY).await;
    }
    assert_eq!(orders(&ca), 3, "a day and a half");
    assert_eq!(rig.state.status().state, WebTlsState::ServingRenewalFailed);

    rig.ahead.store(0, Ordering::SeqCst);
    rig.pass(CHECK_EVERY).await;
    let status = rig.until("over", |s| s.last_error.is_none()).await;
    assert_eq!(status.state, WebTlsState::Serving);
    assert_eq!(status.next_attempt, None);
    assert_eq!(orders(&ca), 3);
    rig.end().await;
}

#[tokio::test]
async fn a_stop_during_an_attempt_is_no_failure() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    ca.lock().unwrap().hang_at = Some("chall");
    let rig = start(acme, Some(cf_token()));
    rig.until("the record written", |_| {
        cf_api.lock().unwrap().records.len() == 1
    })
    .await;
    let state = rig.state.clone();
    rig.end().await;
    assert_eq!(state.status().last_error, None);
    assert!(
        cf_api.lock().unwrap().records.is_empty(),
        "its record is gone"
    );
}
