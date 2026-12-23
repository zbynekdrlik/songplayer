//! #382: an output that waits for its network adapter: a look every 2 s with
//! no backoff and one WARN, a start by itself, and an address change that
//! starts it again after 2 s however short the run was.

use super::fake::{FakeDevice, dvs};
use super::*;
use crate::dante_guard::leg::NoPlace;
use crate::test_log::{Captured, capturing};
use sp_core::audio_outputs::DanteDest;

const T0: i64 = 17_900_000_000_000_000;
const S: i64 = 10_000_000;

fn out() -> AsioOut {
    let dest = DanteDest {
        device: "songplayer-snv".into(),
        ip: String::new(),
        nic: Some("Dante70".into()),
        latency_ms: None,
    };
    AsioOut::for_dante(&OutputEntry::dante("out-4", "Dante", dest)).unwrap()
}

fn no_address() -> Reason {
    Reason::Place(NoPlace::NoAddress {
        nic: "Dante70".into(),
    })
}

/// Step every 100 ms over `s` seconds from `t`; the instants an open came.
fn opens(w: &mut AsioWorker, o: &AsioOut, d: &mut FakeDevice, t: &mut i64, s: i64) -> Vec<i64> {
    let mut at = Vec::new();
    for _ in 0..s * 10 {
        let before = d.opened.len();
        w.step(o, d, *t, None);
        if d.opened.len() > before {
            at.push((*t - T0) / S);
        }
        d.drain(1);
        *t += S / 10;
    }
    at
}

#[test]
fn a_missing_address_is_looked_for_every_2_s_and_warned_once() {
    let o = out();
    let unknown = || {
        Reason::Place(NoPlace::NoAdapter {
            nic: "Dante70".into(),
            present: vec!["Ethernet 4".into()],
        })
    };
    let mut answers: Vec<_> = (0..20).map(|_| Err(no_address())).collect();
    answers.extend([Err(unknown()), Err(unknown()), Ok(dvs(48_000.0))]);
    let mut d = FakeDevice::answering(answers);
    let mut w = AsioWorker::new(T0);
    let mut t = T0;
    let cap = Captured::default();
    let at = tracing::subscriber::with_default(capturing(&cap), || {
        let first = opens(&mut w, &o, &mut d, &mut t, 1);
        let snap = o.snapshot();
        assert_eq!((snap.state, snap.reason), ("waiting", Some(no_address())));
        assert_eq!(snap.status.reason_code, Some("no_address"));
        assert!(snap.status.retry_in_s.is_some_and(|s| s <= 2.0));
        [first, opens(&mut w, &o, &mut d, &mut t, 45)].concat()
    });
    let every_2_s: Vec<i64> = (0..23).map(|k| 2 * k).collect();
    assert_eq!(at, every_2_s, "no backoff, and it starts by itself");
    let snap = o.snapshot();
    assert_eq!((snap.state, snap.reason), ("running", None));
    assert_eq!(snap.status.resets, 0, "a wait is no fault");
    let warns: Vec<String> = cap
        .lines_with("opening the driver failed")
        .into_iter()
        .filter(|l| l.contains("WARN"))
        .collect();
    assert_eq!(warns.len(), 2, "one for each reason: {warns:#?}");
}

/// A failed open that is no wait keeps its backoff, and the waits between
/// do not lengthen it.
#[test]
fn a_wait_for_the_adapter_does_not_lengthen_the_backoff() {
    let o = out();
    let failed = || Err(Reason::Failed("ARC on UDP 4440: in use".into()));
    let mut d = FakeDevice::answering(vec![
        Err(no_address()),
        Err(no_address()),
        failed(),
        failed(),
        Ok(dvs(48_000.0)),
    ]);
    let mut w = AsioWorker::new(T0);
    let mut t = T0;
    let at = opens(&mut w, &o, &mut d, &mut t, 20);
    // 2 s, 2 s, then the backoff's own 2 s and 10 s.
    assert_eq!(at, [0, 2, 4, 6, 16]);
}

#[test]
fn a_changed_address_starts_the_output_again_after_2_s() {
    let o = out();
    let mut d = FakeDevice::answering(vec![Ok(dvs(48_000.0)), Ok(dvs(48_000.0))]);
    let mut w = AsioWorker::new(T0);
    let mut t = T0;
    opens(&mut w, &o, &mut d, &mut t, 1);
    for change in 1..=3 {
        d.events.push_back(DeviceEvents {
            address_changed: true,
            ..Default::default()
        });
        w.step(&o, &mut d, t, None);
        let snap = o.snapshot();
        assert_eq!(
            (snap.state, snap.reason),
            ("waiting", Some(Reason::AddressChanged))
        );
        assert_eq!(snap.status.reason_code, Some("address_changed"));
        assert_eq!(snap.status.retry_in_s, Some(2.0), "change {change}");
        assert_eq!(snap.status.resets, change, "an interruption is counted");
        opens(&mut w, &o, &mut d, &mut t, 3);
        assert_eq!(o.snapshot().state, "running");
    }
}

/// The close for a changed address is no failure: an open that fails after it
/// starts the backoff at its first step.
#[test]
fn a_changed_address_does_not_lengthen_the_backoff() {
    let o = out();
    let failed = || Err(Reason::Failed("ARC on UDP 4440: in use".into()));
    let mut d = FakeDevice::answering(vec![
        Ok(dvs(48_000.0)),
        failed(),
        failed(),
        Ok(dvs(48_000.0)),
    ]);
    let mut w = AsioWorker::new(T0);
    let mut t = T0;
    assert_eq!(opens(&mut w, &o, &mut d, &mut t, 1), [0]);
    d.events.push_back(DeviceEvents {
        address_changed: true,
        ..Default::default()
    });
    // Closed at 1 s: 2 s to the next look, then the backoff's 2 s and 10 s.
    assert_eq!(opens(&mut w, &o, &mut d, &mut t, 20), [3, 5, 15]);
}
