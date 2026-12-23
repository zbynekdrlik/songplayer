use super::*;

const NAME: &str = "sp.example.org";

fn addr() -> SocketAddr {
    "0.0.0.0:443".parse().unwrap()
}

#[test]
fn off_until_a_name_is_set_and_again_once_it_is_cleared() {
    let web_tls = WebTls::default();
    assert_eq!(web_tls.status(), WebTlsStatus::default());
    web_tls.begin(Some(NAME));
    web_tls.bound(addr());
    web_tls.serving(5_000);
    web_tls.stored(Some("disk full".into()));
    web_tls.failed(Failure::Attempt("x".into()), 60);
    web_tls.bind_failed("y".into());
    web_tls.begin(None);
    assert_eq!(web_tls.status(), WebTlsStatus::default(), "nothing is kept");
}

#[test]
fn it_waits_until_both_the_port_and_a_certificate_are_there() {
    let web_tls = WebTls::default();
    web_tls.begin(Some(NAME));
    let status = web_tls.status();
    assert_eq!(status.name.as_deref(), Some(NAME));
    assert_eq!(
        (status.state, status.listening),
        (WebTlsState::Waiting, false)
    );
    assert_eq!(status.last_error, None);
    // The port alone.
    web_tls.bound(addr());
    assert_eq!(web_tls.bound_addr(), Some(addr()));
    let status = web_tls.status();
    assert_eq!(
        (status.state, status.listening),
        (WebTlsState::Waiting, true)
    );
    // With a certificate.
    web_tls.serving(5_000);
    let status = web_tls.status();
    assert_eq!(status.state, WebTlsState::Serving);
    assert_eq!(status.not_after, Some(5_000));
    assert_eq!((status.last_error, status.next_attempt), (None, None));
    // The certificate alone: not served.
    web_tls.unbound();
    let status = web_tls.status();
    assert_eq!(
        (status.state, status.listening),
        (WebTlsState::Waiting, false)
    );
    assert_eq!(web_tls.bound_addr(), None);
}

#[test]
fn a_missing_token_is_a_state_of_its_own_until_a_certificate_is_served() {
    let web_tls = WebTls::default();
    web_tls.begin(Some(NAME));
    assert!(web_tls.failed(Failure::NoToken, 300), "a new reason");
    assert!(!web_tls.failed(Failure::NoToken, 600), "the same again");
    let status = web_tls.status();
    assert_eq!(status.state, WebTlsState::NoToken);
    assert_eq!(
        status.last_error.as_deref(),
        Some("no Cloudflare token (acme_cf_token) to get a certificate with")
    );
    assert_eq!(status.next_attempt, Some(600));
    web_tls.bound(addr());
    assert_eq!(web_tls.status().state, WebTlsState::NoToken);
    // With an old certificate it is a failed renewal.
    web_tls.serving(5_000);
    web_tls.failed(Failure::NoToken, 300);
    assert_eq!(web_tls.status().state, WebTlsState::ServingRenewalFailed);
}

#[test]
fn a_failed_renewal_keeps_the_served_certificate_on_the_status() {
    let web_tls = WebTls::default();
    web_tls.begin(Some(NAME));
    web_tls.bound(addr());
    assert!(web_tls.failed(Failure::Attempt("HTTP 500".into()), 60));
    assert_eq!(web_tls.status().state, WebTlsState::Waiting);
    web_tls.serving(5_000);
    assert!(web_tls.failed(Failure::Attempt("HTTP 500".into()), 60));
    assert!(web_tls.failed(Failure::Attempt("HTTP 502".into()), 120));
    let status = web_tls.status();
    assert_eq!(status.state, WebTlsState::ServingRenewalFailed);
    assert_eq!(status.not_after, Some(5_000));
    assert_eq!(status.last_error.as_deref(), Some("HTTP 502"));
    assert_eq!(status.next_attempt, Some(120));
    web_tls.serving(9_000);
    let status = web_tls.status();
    assert_eq!(status.state, WebTlsState::Serving);
    assert_eq!((status.last_error, status.next_attempt), (None, None));
}

#[test]
fn a_taken_port_is_the_first_thing_named() {
    let web_tls = WebTls::default();
    web_tls.begin(Some(NAME));
    web_tls.serving(5_000);
    web_tls.stored(Some("disk full".into()));
    assert_eq!(web_tls.status().last_error.as_deref(), Some("disk full"));
    web_tls.failed(Failure::Attempt("HTTP 500".into()), 60);
    assert_eq!(web_tls.status().last_error.as_deref(), Some("HTTP 500"));
    assert!(web_tls.bind_failed("in use".into()), "a new reason");
    assert!(!web_tls.bind_failed("in use".into()), "the same again");
    let status = web_tls.status();
    assert_eq!(status.last_error.as_deref(), Some("in use"));
    assert_eq!(status.state, WebTlsState::Waiting);
    web_tls.bound(addr());
    assert_eq!(web_tls.status().last_error.as_deref(), Some("HTTP 500"));
}

#[test]
fn a_failure_is_over_once_no_new_certificate_is_needed() {
    let web_tls = WebTls::default();
    web_tls.begin(Some(NAME));
    web_tls.bound(addr());
    web_tls.serving(5_000);
    web_tls.failed(Failure::StillDue(29), 600);
    let status = web_tls.status();
    assert_eq!(status.state, WebTlsState::ServingRenewalFailed);
    assert_eq!(
        status.last_error.as_deref(),
        Some(
            "the new certificate is itself due for renewal (29 days left by this PC's clock): is the clock right?"
        )
    );
    web_tls.settled();
    let status = web_tls.status();
    assert_eq!(status.state, WebTlsState::Serving);
    assert_eq!(status.not_after, Some(5_000), "still served");
    assert_eq!((status.last_error, status.next_attempt), (None, None));
}

#[test]
fn the_process_has_one_state() {
    assert!(Arc::ptr_eq(global(), global()));
}
