use std::collections::VecDeque;

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;

/// 10 MHz, Windows' usual rate: a tick is 100 ns.
const HZ: i64 = 10_000_000;

fn anchor() -> Anchor {
    Anchor {
        at: Instant::now() + Duration::from_secs(100),
        mono: 5_000_000,
    }
}

fn body(sender: serde_json::Value, hz: i64, now: i64, arrivals: &[(i64, u64)]) -> Vec<u8> {
    let arrivals: Vec<_> = arrivals
        .iter()
        .map(|(qpc, late)| serde_json::json!({"qpc": qpc, "exact": true, "late_max_us": late}))
        .collect();
    let json = serde_json::json!({
        "sender": sender, "qpc_hz": hz, "qpc_now": now, "arrivals": arrivals,
        "a_later_engine": "adds fields",
    });
    serde_json::to_vec(&json).unwrap()
}

fn told(at: Instant, late_us: u64) -> Arrival {
    let late = Duration::from_micros(late_us);
    Arrival { at, late }
}

fn screen() -> serde_json::Value {
    "Arena - Screen 2".into()
}

#[test]
fn the_arrivals_become_instants() {
    let anchor = anchor();
    let read = |hz, now, entries: &[(i64, u64)], asked| {
        arrivals(&body(screen(), hz, now, entries), asked, anchor)
    };
    // 100 ns before the anchor, 1 and 3 ms after it; one from after the
    // answer.
    let got = read(
        HZ,
        5_040_000,
        &[
            (4_999_999, 800),
            (5_010_000, 4_000),
            (5_030_000, 0),
            (5_040_001, 800),
        ],
        (5_035_000, 5_045_000),
    );
    let expected = [
        told(anchor.at - Duration::from_nanos(100), 800),
        told(anchor.at + Duration::from_millis(1), 4_000),
        told(anchor.at + Duration::from_millis(3), 0),
    ];
    assert_eq!(got.as_deref(), Ok(expected.as_slice()));
    // Another rate: 2 MHz, 500 ns a tick.
    let got = read(
        2_000_000,
        1_008_000,
        &[(1_008_000, 800)],
        (5_035_000, 5_045_000),
    );
    assert_eq!(
        got,
        Ok(vec![told(anchor.at + Duration::from_millis(4), 800)])
    );
}

#[test]
fn another_counter_is_refused() {
    let read = |now| {
        let body = body(screen(), HZ, now, &[]);
        arrivals(&body, (5_000_000, 5_020_000), anchor())
    };
    // 1 ms outside the request is the most.
    assert_eq!(read(4_990_000), Ok(vec![]));
    assert_eq!(read(4_989_999), Err(Engine::BadAnswer));
    assert_eq!(read(5_030_000), Ok(vec![]));
    assert_eq!(read(5_030_001), Err(Engine::BadAnswer));
}

#[test]
fn an_answer_that_is_not_arenas_is_named() {
    let asked = (5_000_000, 5_000_000);
    let read = |body: &[u8]| arrivals(body, asked, anchor());
    let of = |sender: serde_json::Value| read(&body(sender, HZ, 5_000_000, &[]));
    assert_eq!(of(screen()), Ok(vec![]));
    assert_eq!(of("SP-program-MAX".into()), Err(Engine::OtherSender));
    assert_eq!(of(serde_json::Value::Null), Err(Engine::OtherSender));
    assert_eq!(read(b"<html>"), Err(Engine::BadAnswer));
    // An engine before 0.2.34 does not say how late.
    let old = br#"{"sender": "Arena - Screen 2", "qpc_hz": 10000000,
        "qpc_now": 5000000, "arrivals": [{"qpc": 4999000, "exact": true}]}"#;
    assert_eq!(read(old), Err(Engine::Old));
    let no_rate = body(screen(), 0, 5_000_000, &[]);
    assert_eq!(read(&no_rate), Err(Engine::BadAnswer));
}

/// Whatever integers an answer holds, it is read or refused, never a panic.
#[test]
fn integers_past_the_clock_are_refused() {
    let asked = (5_000_000, 5_020_000);
    let read = |hz, now, entries: &[(i64, u64)]| {
        arrivals(&body(screen(), hz, now, entries), asked, anchor())
    };
    for now in [i64::MAX, i64::MIN] {
        for hz in [1, HZ, i64::MAX] {
            assert_eq!(read(hz, now, &[]), Err(Engine::BadAnswer), "{now} {hz}");
        }
    }
    // Pictures no `Instant` can hold are left out; the good one stays.
    let entries = [(i64::MIN, 800), (i64::MIN / 50, 800), (5_000_000, u64::MAX)];
    let got = read(HZ, 5_010_000, &entries).expect("an answer");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].late, Duration::from_micros(u64::MAX));
}

#[test]
fn the_anchor_is_the_tightest_read() {
    let t0 = Instant::now();
    let us = Duration::from_micros(1);
    // (start, how long): the third is the tightest, a later equal one is
    // not taken, the ninth is not read.
    let mut reads: VecDeque<_> = [9, 5, 2, 7, 2, 4, 6, 8, 1]
        .into_iter()
        .enumerate()
        .map(|(i, long)| {
            let at = t0 + us * 100 * i as u32;
            (at, i as i64, at + us * long)
        })
        .collect();
    let anchor = Anchor::read(|| reads.pop_front().expect("eight reads"));
    assert_eq!((anchor.at, anchor.mono), (t0 + us * 200, 2));
    assert_eq!(reads.len(), 1);
}

#[test]
fn an_absent_engine_is_asked_less_often() {
    for engine in [Engine::Unreachable, Engine::Old] {
        assert_eq!(wait_after(engine), Duration::from_secs(5));
    }
    for engine in [Engine::Ok, Engine::OtherSender, Engine::BadAnswer] {
        assert_eq!(wait_after(engine), Duration::from_secs(1));
    }
}

/// The engine as it answers: 26 pictures, one refresh of 60 Hz apart, the
/// last one now.
struct Arrivals;

impl Respond for Arrivals {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let now = mono_100ns();
        let arrivals: Vec<(i64, u64)> = (0..26).map(|i| (now - (25 - i) * 166_667, 800)).collect();
        ResponseTemplate::new(200).set_body_bytes(body(screen(), HZ, now, &arrivals))
    }
}

/// An answer of this many bytes, spaces after the JSON.
struct Padded(usize);

impl Respond for Padded {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let mut body = body(screen(), HZ, mono_100ns(), &[]);
        body.resize(self.0, b' ');
        ResponseTemplate::new(200).set_body_bytes(body)
    }
}

async fn serve(answer: impl Respond + 'static) -> (MockServer, String) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/arrivals"))
        .respond_with(answer)
        .mount(&server)
        .await;
    let url = format!("{}/api/arrivals", server.uri());
    (server, url)
}

#[tokio::test]
async fn a_request_gives_arrivals_or_the_reason() {
    let http = reqwest::Client::new();
    let anchor = Anchor {
        at: Instant::now() + Duration::from_secs(100),
        mono: mono_100ns(),
    };
    let (_server, url) = serve(Arrivals).await;
    assert_eq!(ask(&http, &url, anchor).await.map(|a| a.len()), Ok(26));
    for (status, why) in [(404, Engine::Old), (500, Engine::BadAnswer)] {
        let (_server, url) = serve(ResponseTemplate::new(status)).await;
        assert_eq!(ask(&http, &url, anchor).await, Err(why));
    }
    // 256 KiB is the most an answer may hold (128 pictures take ~10).
    for (bytes, expected) in [(262_144, Ok(vec![])), (262_145, Err(Engine::BadAnswer))] {
        let (_server, url) = serve(Padded(bytes)).await;
        assert_eq!(ask(&http, &url, anchor).await, expected, "{bytes}");
    }
    let gone = "http://127.0.0.1:1/api/arrivals";
    assert_eq!(ask(&http, gone, anchor).await, Err(Engine::Unreachable));
}

/// Wait (bounded: 20 s) until the engine's state is `word`.
async fn reads(max: &MaxOut, word: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while max.arena.status(Instant::now()).engine != word {
        assert!(Instant::now() < deadline, "never {word}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn the_task_hands_arrivals_over_and_ends_at_shutdown() {
    let max = Arc::new(MaxOut::new());
    max.set_enabled(true);
    let (shutdown, _) = broadcast::channel(1);
    let (_server, url) = serve(Arrivals).await;
    let task = tokio::spawn(run(max.clone(), url, shutdown.subscribe()));
    reads(&max, "ok").await;
    let now = Instant::now();
    assert!(max.arena.choose(None, now).is_some(), "a grid at once");
    assert!(max.arena.status(now).arrival_age_ms.is_some());
    shutdown.send(()).unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(20), task).await;
    ended.expect("the task ends on shutdown").unwrap();
}

#[tokio::test]
async fn the_task_says_why_there_are_none_and_asks_nothing_while_max_is_off() {
    let (shutdown, _) = broadcast::channel(1);
    let max = Arc::new(MaxOut::new());
    max.set_enabled(true);
    let (_server, url) = serve(ResponseTemplate::new(404)).await;
    tokio::spawn(run(max.clone(), url, shutdown.subscribe()));
    reads(&max, "old").await;

    let off = Arc::new(MaxOut::new());
    let (server, url) = serve(Arrivals).await;
    let task = tokio::spawn(run(off.clone(), url, shutdown.subscribe()));
    // Its first round is over once it waits: the shutdown ends that wait.
    tokio::task::yield_now().await;
    shutdown.send(()).unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(20), task).await;
    ended.expect("the task ends on shutdown").unwrap();
    assert!(server.received_requests().await.unwrap().is_empty());
    assert_eq!(off.arena.status(Instant::now()).engine, "not_asked");
}
