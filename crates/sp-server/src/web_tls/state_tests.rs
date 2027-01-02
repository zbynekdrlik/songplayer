use super::*;

const NAME: &str = "sp.example.org";

fn addr() -> SocketAddr {
    "0.0.0.0:443".parse().unwrap()
}

fn https(until: Option<u64>, error: Option<&str>) -> Https {
    Https {
        name: NAME.into(),
        until,
        error: error.map(str::to_string),
    }
}

/// On for [`NAME`], with the number of its present `keep`.
fn begun() -> (WebTls, u64) {
    let web_tls = WebTls::default();
    web_tls.begin(Some(NAME));
    let keep = web_tls.keeping();
    (web_tls, keep)
}

#[test]
fn off_until_a_name_is_set_and_again_once_it_is_cleared() {
    let web_tls = WebTls::default();
    assert_eq!(web_tls.status(), WebTlsStatus::default());
    web_tls.begin(Some(NAME));
    let keep = web_tls.keeping();
    web_tls.bound(addr());
    web_tls.told(keep, https(Some(5_000), Some("x")));
    web_tls.bind_failed("y".into());
    web_tls.begin(None);
    assert_eq!(web_tls.status(), WebTlsStatus::default(), "nothing is kept");
    // What the ended `keep` still tells is not heard.
    web_tls.told(keep, https(Some(5_000), Some("x")));
    assert_eq!(web_tls.status(), WebTlsStatus::default());
}

#[test]
fn it_waits_until_both_the_port_and_a_certificate_are_there() {
    let (web_tls, keep) = begun();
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
    web_tls.told(keep, https(Some(5_000), None));
    let status = web_tls.status();
    assert_eq!(status.state, WebTlsState::Serving);
    assert_eq!(status.not_after, Some(5_000));
    assert_eq!(status.last_error, None);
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
    let (web_tls, keep) = begun();
    web_tls.told(keep, https(None, Some(NO_TOKEN)));
    let status = web_tls.status();
    assert_eq!(status.state, WebTlsState::NoToken);
    assert_eq!(status.last_error.as_deref(), Some(NO_TOKEN));
    web_tls.bound(addr());
    assert_eq!(web_tls.status().state, WebTlsState::NoToken);
    // With an old certificate it is a failed renewal.
    web_tls.told(keep, https(Some(5_000), Some(NO_TOKEN)));
    assert_eq!(web_tls.status().state, WebTlsState::ServingRenewalFailed);
}

#[test]
fn a_failed_renewal_keeps_the_served_certificate_on_the_status() {
    let (web_tls, keep) = begun();
    web_tls.bound(addr());
    web_tls.told(keep, https(None, Some("HTTP 500")));
    assert_eq!(web_tls.status().state, WebTlsState::Waiting);
    web_tls.told(keep, https(Some(5_000), Some("HTTP 502")));
    let status = web_tls.status();
    assert_eq!(status.state, WebTlsState::ServingRenewalFailed);
    assert_eq!(status.not_after, Some(5_000));
    assert_eq!(status.last_error.as_deref(), Some("HTTP 502"));
    web_tls.told(keep, https(Some(9_000), None));
    let status = web_tls.status();
    assert_eq!(status.state, WebTlsState::Serving);
    assert_eq!((status.not_after, status.last_error), (Some(9_000), None));
}

#[test]
fn a_taken_port_is_the_first_thing_named() {
    let (web_tls, keep) = begun();
    web_tls.told(keep, https(Some(5_000), Some("HTTP 500")));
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
fn only_the_present_keep_is_heard() {
    let (web_tls, first) = begun();
    web_tls.bound(addr());
    let second = web_tls.keeping();
    web_tls.told(second, https(Some(9_000), None));
    web_tls.told(first, https(Some(5_000), Some("HTTP 403")));
    let status = web_tls.status();
    assert_eq!(status.state, WebTlsState::Serving);
    assert_eq!((status.not_after, status.last_error), (Some(9_000), None));
}

#[test]
fn a_keep_of_the_name_before_is_not_heard_for_the_next_one() {
    let (web_tls, first) = begun();
    web_tls.begin(Some("other.example.org"));
    web_tls.keeping();
    web_tls.told(first, https(Some(5_000), Some("HTTP 403")));
    let status = web_tls.status();
    assert_eq!((status.not_after, status.last_error), (None, None));
}

#[test]
fn the_process_has_one_state() {
    assert!(Arc::ptr_eq(global(), global()));
}

/// Another program had the port and is gone (#448): nobody gets in any more.
#[test]
fn a_port_lost_while_serving_is_no_longer_listening() {
    let (web_tls, keep) = begun();
    web_tls.told(keep, https(Some(5_000), None));
    web_tls.bound(addr());
    assert!(web_tls.bind_failed("taken".into()));
    assert!(!web_tls.bind_failed("taken".into()), "said once");
    let status = web_tls.status();
    assert_eq!(
        (status.state, status.listening),
        (WebTlsState::Waiting, false)
    );
    assert_eq!(status.last_error.as_deref(), Some("taken"));
    web_tls.bound(addr());
    assert_eq!(web_tls.status().state, WebTlsState::Serving);
}
