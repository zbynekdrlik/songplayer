//! #357: `NdiLink` — the epoch at every change, a drained span handed back
//! only as a `Weak`, and the helpers' wait for the next span.

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use super::NdiLink;

/// A fake span: its value names it.
type Span = Arc<u32>;

/// Well under a mutant's timeout: a waiter that never wakes fails here.
const BOUND: Duration = Duration::from_secs(5);

#[test]
fn a_new_link_has_no_span_at_epoch_0() {
    let link: NdiLink<u32> = NdiLink::new();
    assert_eq!(link.epoch(), 0);
    let (epoch, span) = link.current();
    assert_eq!(epoch, 0);
    assert!(span.is_none());
    let default: NdiLink<u32> = NdiLink::default();
    assert_eq!((default.epoch(), default.current().1), (0, None));
}

#[test]
fn every_publish_and_drain_moves_the_epoch_on() {
    let link = NdiLink::new();
    assert_eq!(link.publish(Arc::new(7)), 1);
    assert_eq!(link.epoch(), 1);
    assert_eq!(link.current(), (1, Some(Arc::new(7))));
    assert!(link.drain().is_some());
    assert_eq!(link.epoch(), 2);
    assert_eq!(link.current(), (2, None));
    assert_eq!(link.publish(Arc::new(8)), 3);
    assert_eq!(link.current(), (3, Some(Arc::new(8))));
}

#[test]
fn a_drain_with_no_span_still_moves_the_epoch() {
    let link: NdiLink<u32> = NdiLink::new();
    assert!(link.drain().is_none());
    assert_eq!(link.epoch(), 1);
}

#[test]
fn a_drained_span_lives_exactly_as_long_as_its_holders() {
    let link = NdiLink::new();
    link.publish(Arc::new(7));
    let holder: Span = link.current().1.expect("published");
    let weak = link.drain().expect("a span was current");
    assert_eq!(
        weak.strong_count(),
        1,
        "the link keeps nothing, the holder one"
    );
    drop(holder);
    assert_eq!(weak.strong_count(), 0, "gone with its last holder");
    assert!(weak.upgrade().is_none());
}

#[test]
fn wait_runtime_with_no_epoch_takes_the_span_current_now() {
    let link = NdiLink::new();
    link.publish(Arc::new(7));
    assert_eq!(link.wait_runtime(None), Some((1, Arc::new(7))));
}

#[test]
fn wait_runtime_waits_for_a_span_newer_than_the_one_held() {
    let link = Arc::new(NdiLink::new());
    let held = link.publish(Arc::new(7));
    let (tx, rx) = mpsc::channel();
    let waiter = {
        let link = link.clone();
        std::thread::spawn(move || tx.send(link.wait_runtime(Some(held))))
    };
    // Safe direction: correct code can only pass this.
    assert!(
        rx.recv_timeout(Duration::from_millis(200)).is_err(),
        "the span already held is no answer"
    );
    link.drain();
    assert!(
        rx.recv_timeout(Duration::from_millis(200)).is_err(),
        "a drain is no span"
    );
    let epoch = link.publish(Arc::new(8));
    let got = rx.recv_timeout(BOUND).expect("woken by the publish");
    assert_eq!(got, Some((epoch, Arc::new(8))));
    waiter.join().unwrap().expect("the answer was sent");
}

#[test]
fn a_waiter_with_no_span_yet_is_woken_by_the_first_publish() {
    let link = Arc::new(NdiLink::new());
    let (tx, rx) = mpsc::channel();
    let _waiter = {
        let link = link.clone();
        std::thread::spawn(move || tx.send(link.wait_runtime(None)))
    };
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    link.publish(Arc::new(7));
    assert_eq!(rx.recv_timeout(BOUND).unwrap(), Some((1, Arc::new(7))));
}

#[test]
fn stop_ends_every_wait_now_and_later() {
    let link: Arc<NdiLink<u32>> = Arc::new(NdiLink::new());
    let (tx, rx) = mpsc::channel();
    let _waiter = {
        let link = link.clone();
        std::thread::spawn(move || tx.send(link.wait_runtime(None)))
    };
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    link.stop();
    assert_eq!(rx.recv_timeout(BOUND).unwrap(), None, "a waiter ends");
    link.publish(Arc::new(7));
    assert_eq!(link.wait_runtime(None), None, "a later wait ends at once");
}
