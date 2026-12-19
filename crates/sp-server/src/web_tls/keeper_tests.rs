use super::*;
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
fn a_missing_token_is_warned_of_once_a_failed_attempt_each_time() {
    let failed = Failure::Attempt("HTTP 500".into());
    assert!(warns(&failed, true));
    assert!(warns(&failed, false));
    assert!(warns(&Failure::NoToken, true));
    assert!(!warns(&Failure::NoToken, false));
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
    stop: watch::Sender<bool>,
    _token: watch::Sender<Option<String>>,
    task: tokio::task::JoinHandle<()>,
}

async fn start(acme: Acme, token: Option<String>) -> Rig {
    let (served, state) = (Arc::new(ServedCert::default()), Arc::new(WebTls::default()));
    state.begin(Some(NAME));
    state.bound("127.0.0.1:443".parse().unwrap());
    let (stop, stop_rx) = watch::channel(false);
    let (_token, token_rx) = watch::channel(token);
    let keeper = Keeper {
        acme,
        served: served.clone(),
        state: state.clone(),
        token: token_rx,
        stop: stop_rx,
    };
    Rig {
        served,
        state,
        stop,
        _token,
        task: tokio::spawn(keeper.run()),
    }
}

impl Rig {
    async fn until(&self, what: &str, holds: impl Fn(&sp_core::web_tls::WebTlsStatus) -> bool) {
        for _ in 0..1000 {
            if holds(&self.state.status()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never {what}: {:?}", self.state.status());
    }

    async fn end(self) {
        self.stop.send(true).unwrap();
        let ended = tokio::time::timeout(Duration::from_secs(10), self.task).await;
        ended.expect("the keeper ends at its stop").unwrap();
    }
}

#[tokio::test]
async fn a_good_stored_certificate_is_served_and_nobody_is_asked() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    let stored = TestCa::make().pair(NAME, 31);
    acme.store.save(&stored).unwrap();
    let rig = start(acme, Some(cf_token())).await;
    rig.until("served", |s| s.not_after == Some(stored.info.not_after))
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let status = rig.state.status();
    assert_eq!(status.state, sp_core::web_tls::WebTlsState::Serving);
    assert_eq!(status.last_error, None);
    rig.end().await;
    assert!(cf_api.lock().unwrap().calls.is_empty());
    assert!(ca.lock().unwrap().requests.is_empty());
}

#[tokio::test]
async fn a_certificate_that_cannot_be_stored_is_served_all_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, _cf_api, ca) = doubles(dir.path(), NAME).await;
    // The chain's place is taken by a folder: unreadable, and no file can
    // replace it.
    std::fs::create_dir_all(acme.store.cert_path()).unwrap();
    let rig = start(acme, Some(cf_token())).await;
    rig.until("served", |s| s.not_after.is_some()).await;
    let status = rig.state.status();
    assert!(status.not_after.unwrap() > now() + 80 * DAY);
    assert_eq!(status.state, sp_core::web_tls::WebTlsState::Serving);
    let error = status.last_error.unwrap();
    assert!(
        error.starts_with("the certificate could not be stored: "),
        "{error}"
    );
    assert!(format!("{:?}", rig.served).contains("Some"), "it is served");
    rig.end().await;
    let orders = ca.lock().unwrap().requests.clone();
    let orders = orders.iter().filter(|r| *r == "POST /new-order").count();
    assert_eq!(orders, 1, "never asked for twice");
}

#[tokio::test]
async fn a_failure_names_its_reason_and_the_next_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, _cf_api, ca) = doubles(dir.path(), NAME).await;
    ca.lock().unwrap().rate_limited = true;
    let rig = start(acme, Some(cf_token())).await;
    rig.until("failed", |s| s.last_error.is_some()).await;
    let status = rig.state.status();
    assert_eq!(status.state, sp_core::web_tls::WebTlsState::Waiting);
    assert!(status.last_error.unwrap().contains("rateLimited"));
    let wait = status.next_attempt.unwrap() - now();
    assert!((50..=60).contains(&wait), "{wait}");
    rig.end().await;
}

#[tokio::test]
async fn a_stop_during_an_attempt_is_no_failure() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    ca.lock().unwrap().hang_at = Some("chall");
    let rig = start(acme, Some(cf_token())).await;
    for _ in 0..1000 {
        if cf_api.lock().unwrap().records.len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let state = rig.state.clone();
    rig.end().await;
    assert_eq!(state.status().last_error, None);
    assert!(
        cf_api.lock().unwrap().records.is_empty(),
        "its record is gone"
    );
}
