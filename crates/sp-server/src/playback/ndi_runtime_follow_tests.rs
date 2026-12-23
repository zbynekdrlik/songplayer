//! #357: `SpanFollow` over plain values: the objects are let go once the
//! span's epoch moves, built again on a NEWER span by one helper, never
//! waited for; a helper that dies is started again after the retry passes,
//! one that reads the end is the last.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{EpochNow, OPEN_RETRY_PASSES, Open, SpanFollow, SpanHeld};
use crate::playback::ndi_runtime::link::NdiLink;

/// Well under a mutant's timeout.
const BOUND: Duration = Duration::from_secs(5);
const THREAD: &str = "test-open";

/// Every open's `after` argument, in order.
type Afters = Arc<Mutex<Vec<Option<u64>>>>;

/// A follow over `link` whose objects are `100 + epoch`; `afters` records
/// every open's argument.
fn follow_on(link: &Arc<NdiLink<u32>>) -> (SpanFollow<u64>, Afters) {
    let afters = Arc::new(Mutex::new(Vec::new()));
    let reader = link.clone();
    let epoch: EpochNow = Arc::new(move || reader.epoch());
    let (waiter, record) = (link.clone(), afters.clone());
    let open: Open<u64> = Arc::new(move |after| {
        record.lock().unwrap().push(after);
        let (epoch, _span) = waiter.wait_runtime(after)?;
        Some((epoch, 100 + epoch))
    });
    (SpanFollow::new(epoch, open, THREAD), afters)
}

/// Poll until it hands something back, bounded (1 ms apart).
fn poll_until_some(follow: &mut SpanFollow<u64>) -> u64 {
    let start = Instant::now();
    loop {
        if let Some(objects) = follow.poll() {
            return objects;
        }
        assert!(start.elapsed() < BOUND, "nothing was ever handed back");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn the_first_objects_are_built_once_a_span_is_published() {
    let link = Arc::new(NdiLink::new());
    let (mut follow, afters) = follow_on(&link);
    for _ in 0..20 {
        assert_eq!(follow.poll(), None, "no span, nothing");
    }
    assert!(!follow.holds());
    link.publish(Arc::new(1));
    assert_eq!(poll_until_some(&mut follow), 101);
    assert!(follow.holds());
    assert_eq!(follow.counts(), (0, 1));
    assert_eq!(
        afters.lock().unwrap().clone(),
        vec![None],
        "one helper, any span"
    );
}

#[test]
fn objects_of_the_current_span_stay_and_no_helper_runs_meanwhile() {
    let link = Arc::new(NdiLink::new());
    link.publish(Arc::new(1));
    let (mut follow, _) = follow_on(&link);
    poll_until_some(&mut follow);
    for _ in 0..20 {
        assert!(!follow.must_let_go());
        assert_eq!(follow.poll(), None);
    }
    assert!(follow.holds());
    assert!(follow.pending.is_none(), "no open helper while holding");
    assert_eq!(follow.counts(), (0, 1));
}

#[test]
fn a_moved_epoch_lets_go_once_and_the_next_objects_wait_for_a_newer_span() {
    let link = Arc::new(NdiLink::new());
    link.publish(Arc::new(1));
    let (mut follow, afters) = follow_on(&link);
    assert_eq!(poll_until_some(&mut follow), 101);
    link.drain();
    assert!(follow.must_let_go(), "the span moved on");
    assert!(!follow.must_let_go(), "once");
    assert!(!follow.holds());
    for _ in 0..20 {
        assert_eq!(follow.poll(), None, "drained: nothing yet");
        std::thread::sleep(Duration::from_millis(1));
    }
    let epoch = link.publish(Arc::new(2));
    assert_eq!(poll_until_some(&mut follow), 100 + epoch);
    assert_eq!(follow.counts(), (1, 2));
    assert_eq!(afters.lock().unwrap().clone(), vec![None, Some(1)]);
}

#[test]
fn objects_built_on_a_span_already_left_are_let_go_at_the_next_pass() {
    let epoch = Arc::new(AtomicU32::new(4));
    let now = epoch.clone();
    let epoch_now: EpochNow = Arc::new(move || u64::from(now.load(Ordering::SeqCst)));
    let open: Open<u64> = Arc::new(|_| Some((3, 7)));
    let mut follow = SpanFollow::new(epoch_now, open, THREAD);
    assert_eq!(poll_until_some(&mut follow), 7);
    assert!(follow.must_let_go(), "built on 3 while the span reads 4");
    assert_eq!(follow.counts(), (1, 1));
}

#[test]
fn polling_never_waits_for_a_span_that_is_not_there() {
    let link: Arc<NdiLink<u32>> = Arc::new(NdiLink::new());
    let (mut follow, _) = follow_on(&link);
    let start = Instant::now();
    for _ in 0..200 {
        assert_eq!(follow.poll(), None);
    }
    assert!(start.elapsed() < BOUND);
    link.stop(); // let the waiting helper end
}

#[test]
fn a_helper_that_dies_is_started_again_after_the_retry_passes() {
    let calls = Arc::new(AtomicU32::new(0));
    let counted = calls.clone();
    let open: Open<u64> = Arc::new(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        panic!("the open helper dies (a test)");
    });
    let mut follow = SpanFollow::new(Arc::new(|| 1), open, THREAD);
    let start = Instant::now();
    while follow.retry_in == 0 {
        assert!(start.elapsed() < BOUND, "the dead helper was never seen");
        follow.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    for _ in 0..OPEN_RETRY_PASSES {
        follow.poll();
        // Time for a helper started too early to show in the count.
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "none within the retry passes"
    );
    follow.poll();
    let start = Instant::now();
    while calls.load(Ordering::SeqCst) < 2 {
        assert!(
            start.elapsed() < BOUND,
            "no second helper after the retry passes"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_helper_that_reads_the_end_is_the_last() {
    let calls = Arc::new(AtomicU32::new(0));
    let counted = calls.clone();
    let open: Open<u64> = Arc::new(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        None
    });
    let mut follow = SpanFollow::new(Arc::new(|| 1), open, THREAD);
    let start = Instant::now();
    while !follow.stopped {
        assert!(start.elapsed() < BOUND, "the end was never read");
        follow.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
    for _ in 0..(2 * OPEN_RETRY_PASSES) {
        assert_eq!(follow.poll(), None);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(follow.pending.is_none());
}

#[test]
fn the_open_helper_runs_on_a_thread_of_the_holders_name() {
    let name = Arc::new(Mutex::new(None));
    let seen = name.clone();
    let open: Open<u64> = Arc::new(move |_| {
        *seen.lock().unwrap() = std::thread::current().name().map(str::to_string);
        Some((1, 1))
    });
    let mut follow = SpanFollow::new(Arc::new(|| 1), open, THREAD);
    poll_until_some(&mut follow);
    assert_eq!(name.lock().unwrap().as_deref(), Some(THREAD));
}

// --- SpanHeld: a holder that builds on the current span itself ----------------

#[test]
fn span_held_builds_on_the_current_span_and_keeps_it_while_the_epoch_stands() {
    let link: Arc<NdiLink<u32>> = Arc::new(NdiLink::new());
    let reader = link.clone();
    let mut held: SpanHeld<u64> = SpanHeld::new(Arc::new(move || reader.epoch()));
    let make = || {
        let (epoch, span) = link.current();
        span.map(|s| (epoch, u64::from(*s)))
    };
    assert_eq!(held.refresh(make), None);
    assert_eq!(held.get(), None, "nothing while no span is current");
    link.publish(Arc::new(7));
    assert_eq!(held.refresh(make), None);
    assert_eq!(held.get(), Some(&7));
    let calls = std::cell::Cell::new(0);
    let counting = || {
        calls.set(calls.get() + 1);
        make()
    };
    assert_eq!(held.refresh(counting), None);
    assert_eq!(
        calls.get(),
        0,
        "nothing built while held on the current span"
    );
    assert_eq!(held.get(), Some(&7));
}

#[test]
fn span_held_hands_back_what_a_left_span_built_and_builds_again_once_published() {
    let link: Arc<NdiLink<u32>> = Arc::new(NdiLink::new());
    let reader = link.clone();
    let mut held: SpanHeld<u64> = SpanHeld::new(Arc::new(move || reader.epoch()));
    let make = || {
        let (epoch, span) = link.current();
        span.map(|s| (epoch, u64::from(*s)))
    };
    link.publish(Arc::new(7));
    held.refresh(make);
    link.drain();
    assert_eq!(
        held.refresh(make),
        Some(7),
        "the left span's objects come back"
    );
    assert_eq!(held.get(), None, "drained: nothing to build on");
    assert_eq!(held.refresh(make), None, "handed back once");
    link.publish(Arc::new(8));
    assert_eq!(held.refresh(make), None);
    assert_eq!(held.get(), Some(&8));
}
