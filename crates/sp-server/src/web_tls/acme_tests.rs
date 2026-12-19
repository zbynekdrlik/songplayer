//! The real ACME client (instant-acme) against the local ACME double
//! (`acme_double.rs`) and the Cloudflare DNS API double.

use std::path::Path;
use std::sync::Arc;

use super::double::{self as ca_double, SharedCa};
use super::*;
use crate::web_tls::cloudflare::TXT_COMMENT;
use crate::web_tls::cloudflare::double::{self as cf, Shared as CfApi};
use crate::web_tls::test_certs::{DAY, now};

const NAME: &str = "sp.example.org";

/// A token-shaped value (a literal would read as a leaked credential).
pub(crate) fn cf_token() -> String {
    "c".repeat(24)
}

/// The two doubles and a client of `name` pointed at them, its store under
/// `dir`.
pub(crate) async fn doubles(dir: &Path, name: &str) -> (Acme, CfApi, SharedCa) {
    let (cf_base, cf_api) = cf::start(&cf_token(), &[("example.org", "zone-1")]).await;
    let (directory, ca) = ca_double::start(Arc::clone(&cf_api)).await;
    let mut acme = Acme::new(name, CertStore::new(dir, name), HttpClient::new());
    acme.directory = directory;
    acme.cloudflare_api = cf_base;
    acme.propagation = Duration::ZERO;
    acme.retry = RetryPolicy::new()
        .initial_delay(Duration::from_millis(10))
        .timeout(Duration::from_secs(5));
    (acme, cf_api, ca)
}

/// A stop nobody sends.
fn never() -> (watch::Sender<bool>, watch::Receiver<bool>) {
    watch::channel(false)
}

async fn issue(acme: &Acme) -> Result<Pem, String> {
    let (_stop, mut stopped) = never();
    acme.issue(&cf_token(), &mut stopped).await
}

fn count(ca: &SharedCa, start: &str) -> usize {
    let ca = ca.lock().unwrap();
    ca.requests.iter().filter(|r| r.starts_with(start)).count()
}

#[test]
fn the_real_client_asks_lets_encrypt_and_cloudflare() {
    let dir = tempfile::tempdir().unwrap();
    let acme = Acme::new(NAME, CertStore::new(dir.path(), NAME), HttpClient::new());
    assert_eq!(
        acme.directory,
        "https://acme-v02.api.letsencrypt.org/directory"
    );
    assert_eq!(acme.cloudflare_api, "https://api.cloudflare.com/client/v4");
    assert_eq!(acme.propagation, Duration::from_secs(20));
    assert_eq!(acme.attempt_limit, Duration::from_secs(1800));
    let slowest = PROPAGATION + 2 * CA_CHECK + 12 * crate::web_tls::http::TIMEOUT;
    assert!(ATTEMPT_LIMIT > slowest, "{slowest:?}");
}

#[tokio::test]
async fn a_certificate_comes_by_dns01_and_the_record_goes_again() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    let pem = issue(&acme).await.unwrap();
    assert_eq!(pem.info.names, vec![NAME]);
    assert!(pem.info.not_after > now() + 80 * DAY);
    assert!(pem.text.contains("BEGIN CERTIFICATE"));
    assert!(pem.text.contains("PRIVATE KEY"));
    // The challenge record was written, checked by the CA, and removed.
    {
        let api = cf_api.lock().unwrap();
        assert!(api.records.is_empty(), "no record stays");
        let called = |start: &str| api.calls.iter().any(|c| c.starts_with(start));
        assert!(called("POST /zones/zone-1/dns_records"), "{:?}", api.calls);
        assert!(called("DELETE /zones/zone-1/dns_records/rec"));
    }
    let accounts = ca.lock().unwrap().new_accounts.clone();
    assert_eq!(accounts.len(), 1);
    assert!(acme.store.account_path().is_file(), "the account is stored");
    // A second one reuses the stored account, and the CA reuses the account's
    // valid authorization: no new record, no challenge.
    issue(&acme).await.unwrap();
    assert_eq!(count(&ca, "POST /new-account"), 1);
    assert_eq!(count(&ca, "POST /new-order"), 2);
    assert_eq!(count(&ca, "POST /chall/"), 1);
    let api = cf_api.lock().unwrap();
    let written = api
        .calls
        .iter()
        .filter(|c| *c == "POST /zones/zone-1/dns_records")
        .count();
    assert_eq!(written, 1);
}

#[tokio::test]
async fn a_record_a_crashed_attempt_left_is_removed_first() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, cf_api, _ca) = doubles(dir.path(), NAME).await;
    let record = |value: &str, comment: &str| {
        (
            format!("_acme-challenge.{NAME}"),
            value.to_string(),
            comment.to_string(),
        )
    };
    {
        let mut api = cf_api.lock().unwrap();
        api.records
            .insert("stale".into(), record("old-value", TXT_COMMENT));
        // A record another ACME client made is left alone.
        api.records
            .insert("foreign".into(), record("theirs", "certbot"));
    }
    issue(&acme).await.unwrap();
    let api = cf_api.lock().unwrap();
    assert_eq!(api.records.keys().collect::<Vec<_>>(), vec!["foreign"]);
    let first = |call: &str| api.calls.iter().position(|c| c == call);
    assert!(
        first("DELETE /zones/zone-1/dns_records/stale").unwrap()
            < first("POST /zones/zone-1/dns_records").unwrap(),
        "{:?}",
        api.calls
    );
}

#[tokio::test]
async fn a_refused_challenge_is_an_error_and_the_record_still_goes() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    ca.lock().unwrap().refuse_challenges = true;
    let error = issue(&acme).await.unwrap_err();
    assert!(error.starts_with("ACME challenge: "), "{error}");
    assert!(
        error.contains("no TXT record with the key authorization"),
        "{error}"
    );
    let api = cf_api.lock().unwrap();
    assert!(api.records.is_empty(), "removed after the failure too");
    assert!(
        api.calls
            .iter()
            .any(|c| c == "POST /zones/zone-1/dns_records")
    );
}

/// Let's Encrypt answers the challenge first and looks at the record later:
/// the reason then is on the authorization alone.
#[tokio::test]
async fn a_challenge_refused_after_its_answer_names_the_cas_reason() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    ca.lock().unwrap().validate_later = true;
    ca.lock().unwrap().refuse_challenges = true;
    assert_eq!(
        issue(&acme).await.unwrap_err(),
        "the CA did not accept the DNS record: API error: no TXT record with the key \
         authorization (urn:ietf:params:acme:error:unauthorized)"
    );
    assert_eq!(count(&ca, "POST /order/"), 2, "pending, then invalid");
    assert!(cf_api.lock().unwrap().records.is_empty());
}

#[tokio::test]
async fn a_challenge_accepted_after_its_answer_gets_the_certificate() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, _cf_api, ca) = doubles(dir.path(), NAME).await;
    ca.lock().unwrap().validate_later = true;
    let pem = issue(&acme).await.unwrap();
    assert_eq!(pem.info.names, vec![NAME]);
}

#[tokio::test]
async fn a_record_whose_id_was_never_learnt_goes_too() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, cf_api, _ca) = doubles(dir.path(), NAME).await;
    cf_api.lock().unwrap().lose_the_id = true;
    let error = issue(&acme).await.unwrap_err();
    assert!(error.ends_with("HTTP 500: Internal error"), "{error}");
    let api = cf_api.lock().unwrap();
    assert!(api.records.is_empty(), "written, then found and removed");
    let removed = |c: &&String| c.starts_with("DELETE /zones/zone-1/dns_records/rec");
    assert_eq!(api.calls.iter().filter(removed).count(), 1);
}

#[tokio::test]
async fn a_refused_order_names_the_cas_reason() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    ca.lock().unwrap().rate_limited = true;
    let error = issue(&acme).await.unwrap_err();
    assert!(error.starts_with("ACME order: "), "{error}");
    assert!(error.contains("rateLimited"), "{error}");
    assert!(cf_api.lock().unwrap().records.is_empty());
}

#[tokio::test]
async fn an_attempt_that_never_ends_is_cut_off_and_its_record_goes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    ca.lock().unwrap().hang_at = Some("chall");
    acme.attempt_limit = Duration::from_secs(3);
    assert_eq!(
        issue(&acme).await.unwrap_err(),
        "the attempt did not end within 3s"
    );
    assert_eq!(
        count(&ca, "POST /chall/"),
        1,
        "the record was being checked"
    );
    assert!(cf_api.lock().unwrap().records.is_empty());
}

#[tokio::test]
async fn a_stopped_attempt_removes_its_record() {
    let dir = tempfile::tempdir().unwrap();
    let (acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    ca.lock().unwrap().hang_at = Some("chall");
    let (stop, mut stopped) = never();
    let attempt = tokio::spawn(async move { acme.issue(&cf_token(), &mut stopped).await });
    for _ in 0..500 {
        if count(&ca, "POST /chall/") == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(cf_api.lock().unwrap().records.len(), 1, "written");
    stop.send(true).unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(10), attempt).await;
    assert_eq!(
        ended.unwrap().unwrap().unwrap_err(),
        "the attempt was stopped"
    );
    assert!(cf_api.lock().unwrap().records.is_empty());
}

#[tokio::test]
async fn cloudflare_errors_stop_the_attempt_before_the_ca() {
    let dir = tempfile::tempdir().unwrap();
    let (mut acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    acme.name = "sp.elsewhere.org".into();
    let error = issue(&acme).await.unwrap_err();
    assert!(
        error.starts_with("no Cloudflare zone for sp.elsewhere.org"),
        "{error}"
    );
    acme.name = NAME.into();
    cf_api.lock().unwrap().fail = Some((500, "Internal error".into()));
    let error = issue(&acme).await.unwrap_err();
    assert!(error.ends_with("HTTP 500: Internal error"), "{error}");
    assert!(ca.lock().unwrap().requests.is_empty());
}

#[tokio::test]
async fn another_directory_or_a_corrupt_file_gets_a_new_account() {
    let dir = tempfile::tempdir().unwrap();
    let (mut acme, cf_api, ca) = doubles(dir.path(), NAME).await;
    issue(&acme).await.unwrap();
    // Another CA: a new account there.
    let first = std::mem::take(&mut acme.directory);
    let (other, other_ca) = ca_double::start(Arc::clone(&cf_api)).await;
    acme.directory = other;
    issue(&acme).await.unwrap();
    assert_eq!(count(&other_ca, "POST /new-account"), 1);
    // Back to the first one with a file that does not parse.
    acme.directory = first;
    std::fs::write(acme.store.account_path(), b"{not json").unwrap();
    issue(&acme).await.unwrap();
    assert_eq!(count(&ca, "POST /new-account"), 2);
    // An account file that cannot be read is an error, never replaced.
    std::fs::remove_file(acme.store.account_path()).unwrap();
    std::fs::create_dir(acme.store.account_path()).unwrap();
    let error = issue(&acme).await.unwrap_err();
    assert!(error.starts_with("reading the ACME account"), "{error}");
}

#[test]
fn a_stored_account_counts_for_its_own_directory_only() {
    let directory = "https://ca.example/directory";
    let json = serde_json::json!({
        "directory": directory,
        "credentials": {
            "id": "https://ca.example/acct/1",
            "key_pkcs8": "AAAA",
            "directory": directory,
        },
    })
    .to_string();
    assert!(stored_account(&json, directory).is_some());
    assert!(stored_account(&json, "https://other.example/directory").is_none());
    assert!(stored_account("{not json", directory).is_none());
    // The key in a file of another shape never reaches the log.
    let quoted = "QUOTEDVALUE";
    let odd = format!(r#"{{"directory": "{directory}", "credentials": "{quoted}"}}"#);
    let error = serde_json::from_str::<StoredAccount>(&odd)
        .err()
        .expect("a string is no account");
    assert!(
        error.to_string().contains(quoted),
        "serde quotes it: {error}"
    );
    let problem = parse_problem(&error);
    assert!(!problem.contains(quoted), "{problem}");
    assert!(
        problem.starts_with("Data error at line 1 column "),
        "{problem}"
    );
}
