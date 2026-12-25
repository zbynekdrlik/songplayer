use super::*;
use crate::screen_share::rtsp::offer::tests::SCREENSTREAM;

const S: i64 = 1_000_000;
const ASKS_BOTH: &str = "RTP/AVP;unicast;client_port=5000-5001;mode=record, \
                         RTP/AVP/TCP;unicast;interleaved=0-1;mode=record";

fn basic(user: &str, pin: &str) -> String {
    let code = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pin}"));
    format!("Basic {code}")
}

fn bare(method: Method, path: &str) -> rtsp_types::RequestBuilder {
    let uri = rtsp_types::Url::parse(&format!("rtsp://10.77.9.21:8554/tv{path}")).unwrap();
    Request::builder(method, Version::V1_0)
        .request_uri(uri)
        .header(CSEQ, "7")
}

fn ask(method: Method, path: &str) -> rtsp_types::RequestBuilder {
    bare(method, path).header(AUTHORIZATION, basic("tv", "4711"))
}

struct Rig {
    d: Dialogue,
    guard: PinGuard,
    free: bool,
    begun: u32,
}

impl Rig {
    fn new() -> Self {
        Self {
            d: Dialogue::new("4711".into(), "abcd".into()),
            guard: PinGuard::default(),
            free: true,
            begun: 0,
        }
    }

    fn send(&mut self, r: Request<Vec<u8>>, now_us: i64) -> Answer {
        let (free, begun) = (self.free, &mut self.begun);
        self.d.answer(&r, &mut self.guard, now_us, || {
            *begun += 1;
            free
        })
    }

    fn ok(&mut self, r: Request<Vec<u8>>) -> Response<Vec<u8>> {
        let (a, then) = self.send(r, 0);
        assert_eq!((a.status(), then), (StatusCode::Ok, Then::GoOn));
        a
    }

    fn status(&mut self, r: Request<Vec<u8>>) -> StatusCode {
        self.send(r, 0).0.status()
    }

    fn announce(&mut self) {
        self.ok(ask(Method::Announce, "").build(SCREENSTREAM.into()));
    }

    fn setup(&mut self, path: &str, transport: &str) -> Answer {
        let r = ask(Method::Setup, path)
            .header(TRANSPORT, transport)
            .build(Vec::new());
        self.send(r, 0)
    }
}

fn get<'a>(a: &'a Response<Vec<u8>>, name: &HeaderName) -> Option<&'a str> {
    a.header(name).map(|v| v.as_str())
}

/// ScreenStream's own order, from the first question to the goodbye.
#[test]
fn the_apps_dialogue_ends_in_recording_over_tcp() {
    let mut rig = Rig::new();
    // the first question comes without the password, and is asked again
    let (a, then) = rig.send(bare(Method::Options, "").build(Vec::new()), 0);
    assert_eq!((a.status(), then), (StatusCode::Unauthorized, Then::GoOn));
    assert_eq!(get(&a, &CSEQ), Some("7"));
    let how = get(&a, &WWW_AUTHENTICATE).unwrap();
    assert!(how.starts_with("Basic "), "{how}");

    let a = rig.ok(ask(Method::Options, "").build(Vec::new()));
    let public = get(&a, &PUBLIC).unwrap();
    for m in ["ANNOUNCE", "SETUP", "RECORD", "GET_PARAMETER"] {
        assert!(public.contains(m), "{public}");
    }
    assert_eq!(get(&a, &SESSION), None);

    rig.announce();
    let (a, _) = rig.setup("/trackID=0", ASKS_BOTH);
    assert_eq!(
        get(&a, &TRANSPORT),
        Some("RTP/AVP/TCP;unicast;interleaved=0-1;mode=record")
    );
    assert_eq!(get(&a, &SESSION), Some("abcd;timeout=15"));
    let (a, _) = rig.setup(
        "/trackID=1",
        "RTP/AVP/TCP;unicast;interleaved=2-3;mode=record",
    );
    assert_eq!(
        get(&a, &TRANSPORT),
        Some("RTP/AVP/TCP;unicast;interleaved=2-3;mode=record")
    );
    assert_eq!((rig.d.recording(), rig.begun), (None, 0));

    rig.ok(ask(Method::Record, "").build(Vec::new()));
    let on = Channels {
        video: Some(0),
        audio: Some(2),
    };
    assert_eq!((rig.d.recording(), rig.begun), (Some(on), 1));
    rig.ok(ask(Method::GetParameter, "").build(Vec::new()));
    let (a, then) = rig.send(ask(Method::Teardown, "").build(Vec::new()), 0);
    assert_eq!((a.status(), then), (StatusCode::Ok, Then::Close));
}

#[test]
fn any_user_name_opens_with_the_pin_and_only_with_it() {
    for (auth, status, then) in [
        (basic("hocikto", "4711"), StatusCode::Ok, Then::GoOn),
        (basic("tv", "4712"), StatusCode::Unauthorized, Then::Close),
        (basic("4711", ""), StatusCode::Unauthorized, Then::Close),
        ("Digest x".into(), StatusCode::Unauthorized, Then::GoOn),
        ("Basic %%%".into(), StatusCode::Unauthorized, Then::GoOn),
    ] {
        let r = bare(Method::Options, "")
            .header(AUTHORIZATION, auth.clone())
            .build(Vec::new());
        let (a, t) = Rig::new().send(r, 0);
        assert_eq!((a.status(), t), (status, then), "{auth}");
    }
}

/// Nothing at all is reached without the PIN.
#[test]
fn every_request_needs_the_pin() {
    for m in [
        Method::Announce,
        Method::Setup,
        Method::Record,
        Method::GetParameter,
        Method::Teardown,
        Method::Describe,
    ] {
        let mut rig = Rig::new();
        let r = bare(m, "").build(SCREENSTREAM.into());
        assert_eq!(rig.status(r), StatusCode::Unauthorized);
        assert!(rig.d.offer.is_none());
    }
}

#[test]
fn ten_wrong_pins_shut_their_address_out_for_a_minute() {
    let mut g = PinGuard::default();
    for _ in 0..WRONG_PINS - 1 {
        assert!(!g.admits("0000", "4711", 5 * S));
    }
    assert!(
        g.admits("4711", "4711", 5 * S),
        "nine wrong ones are forgiven"
    );
    for _ in 0..WRONG_PINS {
        assert!(!g.admits("0000", "4711", 5 * S));
    }
    assert!(!g.admits("4711", "4711", 5 * S));
    assert!(!g.admits("4711", "4711", 5 * S + LOCKED_US - 1));
    assert!(g.admits("4711", "4711", 5 * S + LOCKED_US));
}

#[test]
fn one_who_guesses_shuts_no_other_phone_out() {
    let ip = |n: u8| IpAddr::from([10, 77, 9, n]);
    let mut g = PinGuards::default();
    for _ in 0..WRONG_PINS {
        assert!(!g.of(ip(1), 0).admits("0000", "4711", 0));
    }
    assert!(!g.of(ip(1), 1).admits("4711", "4711", 1));
    assert!(g.of(ip(2), 1).admits("4711", "4711", 1));
}

/// Many addresses are no way to fill the memory, nor out of a lock.
#[test]
fn only_locked_addresses_are_kept_when_many_come() {
    let ip = |n: usize| IpAddr::from([10, 77, 9, n as u8]);
    let mut g = PinGuards::default();
    for _ in 0..WRONG_PINS {
        g.of(ip(0), 0).admits("0000", "4711", 0);
    }
    for n in 1..GUARDED {
        g.of(ip(n), 1).admits("0000", "4711", 1);
    }
    assert_eq!(g.0.len(), GUARDED);
    g.of(ip(1), 1);
    assert_eq!(g.0.len(), GUARDED, "one already known pushes nobody out");
    g.of(ip(200), 1);
    assert_eq!(g.0.len(), 2);
    assert!(!g.of(ip(0), 1).admits("4711", "4711", 1));
}

#[test]
fn a_transport_without_tcp_is_refused() {
    let mut rig = Rig::new();
    rig.announce();
    for t in [
        "RTP/AVP;unicast;client_port=5000-5001;mode=record",
        "RTP/AVP/TCP;unicast;interleaved=1-2",
        "RTP/AVP/TCP;unicast;interleaved=x",
        "",
    ] {
        let (a, _) = rig.setup("/trackID=0", t);
        assert_eq!(a.status(), StatusCode::UnsupportedTransport, "{t}");
    }
    assert_eq!(rig.d.channels, Channels::default());
}

#[test]
fn a_transport_that_names_no_channels_gets_our_own() {
    let mut rig = Rig::new();
    rig.announce();
    for path in ["/trackID=1", "/trackID=0"] {
        let (a, _) = rig.setup(path, "RTP/AVP/TCP;unicast;mode=record");
        assert_eq!(a.status(), StatusCode::Ok);
    }
    let own = Channels {
        video: Some(0),
        audio: Some(2),
    };
    assert_eq!(rig.d.channels, own);
}

#[test]
fn a_step_out_of_order_or_unknown_is_refused() {
    let mut rig = Rig::new();
    let record = || ask(Method::Record, "").build(Vec::new());
    let wrong = StatusCode::MethodNotValidInThisState;
    assert_eq!(rig.setup("/trackID=0", ASKS_BOTH).0.status(), wrong);
    assert_eq!(rig.status(record()), wrong);
    rig.announce();
    assert_eq!(rig.status(record()), wrong, "no stream is set up");
    for path in ["/trackID=9", "/xtrackID=0", ""] {
        let (a, _) = rig.setup(path, ASKS_BOTH);
        assert_eq!(a.status(), StatusCode::NotFound, "{path}");
    }
    rig.setup("/trackID=0", ASKS_BOTH);
    rig.ok(record());
    assert_eq!(rig.status(record()), wrong);
    assert_eq!(rig.setup("/trackID=1", ASKS_BOTH).0.status(), wrong);
    let again = ask(Method::Announce, "").build(SCREENSTREAM.into());
    assert_eq!(rig.status(again), wrong);
    assert_eq!(rig.begun, 1);
    let r = ask(Method::Describe, "").build(Vec::new());
    assert_eq!(rig.status(r), StatusCode::MethodNotAllowed);
}

#[test]
fn a_refused_offer_and_a_taken_share_say_why() {
    let mut rig = Rig::new();
    let hevc = SCREENSTREAM.replace("H264/", "H265/");
    let (a, _) = rig.send(ask(Method::Announce, "").build(hevc.into()), 0);
    assert_eq!(a.status(), StatusCode::UnsupportedMediaType);
    assert!(a.reason_phrase().contains("H.264"));

    rig.announce();
    rig.setup("/trackID=0", ASKS_BOTH);
    rig.free = false;
    let record = || ask(Method::Record, "").build(Vec::new());
    let (a, then) = rig.send(record(), 0);
    assert_eq!(
        (a.status(), then),
        (StatusCode::ServiceUnavailable, Then::GoOn)
    );
    assert_eq!(a.reason_phrase(), "Somebody else is sharing now");
    assert_eq!(rig.d.recording(), None);
    rig.free = true;
    rig.ok(record());
}
