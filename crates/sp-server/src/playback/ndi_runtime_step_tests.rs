//! #357: the supervisor's step over a fake span: the new span starts only
//! once the old one is dead, a holder that never lets go gets one WARN and
//! no second span, a failed start is retried, the port wait runs before
//! the publish.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::Duration;

use super::super::link::NdiLink;
use super::{GONE_POLL, PENDING_WARN_AFTER_POLLS, START_RETRY, Step, polls_ms, reinit};

/// Far more waits than any test needs: a loop that never ends (a mutant)
/// stops here instead of hanging the gate.
const ENOUGH: u32 = 1_000;

/// Run one step over `link` while a holder keeps the current span until
/// `release_after` looks (never when `None`), stopping after `stop_after`
/// waits. Returns the step, how many spans were started, and the waits.
fn step_with_holder(
    link: &NdiLink<u32>,
    release_after: Option<u32>,
    stop_after: u32,
) -> (Step, u32, Vec<Duration>) {
    let holder = RefCell::new(link.current().1);
    let started = Cell::new(0u32);
    let waits = RefCell::new(Vec::new());
    let step = reinit(
        link,
        || {
            assert!(
                holder.borrow().is_none(),
                "a new span started while the old one lived"
            );
            started.set(started.get() + 1);
            Ok(Arc::new(100 + started.get()))
        },
        || {},
        |d| {
            waits.borrow_mut().push(d);
            let n = waits.borrow().len() as u32;
            if release_after == Some(n) {
                holder.borrow_mut().take();
            }
            n < stop_after
        },
    );
    (step, started.get(), waits.into_inner())
}

#[test]
fn the_first_start_has_nothing_to_wait_for() {
    let link = NdiLink::new();
    let (step, started, waits) = step_with_holder(&link, None, ENOUGH);
    assert_eq!(
        step,
        Step::Published {
            epoch: 2,
            polls: 0,
            start_failures: 0,
            warned: false
        }
    );
    assert_eq!(started, 1);
    assert!(waits.is_empty());
    assert_eq!(link.current(), (2, Some(Arc::new(101))));
}

#[test]
fn a_new_span_starts_only_after_the_last_holder_let_the_old_one_go() {
    let link = NdiLink::new();
    link.publish(Arc::new(7));
    let (step, started, waits) = step_with_holder(&link, Some(3), ENOUGH);
    assert_eq!(
        step,
        Step::Published {
            epoch: 3,
            polls: 3,
            start_failures: 0,
            warned: false
        }
    );
    assert_eq!(started, 1);
    assert_eq!(waits, vec![GONE_POLL; 3], "one look per poll");
    assert_eq!(link.current(), (3, Some(Arc::new(101))));
}

#[test]
fn an_old_span_kept_past_the_bound_warns_once_and_still_gets_no_second_span() {
    let link = NdiLink::new();
    link.publish(Arc::new(7));
    let (step, started, _) = step_with_holder(&link, Some(PENDING_WARN_AFTER_POLLS + 5), ENOUGH);
    assert_eq!(
        step,
        Step::Published {
            epoch: 3,
            polls: PENDING_WARN_AFTER_POLLS + 5,
            start_failures: 0,
            warned: true
        }
    );
    assert_eq!(started, 1);
}

#[test]
fn an_old_span_let_go_just_before_the_bound_warns_nothing() {
    let link = NdiLink::new();
    link.publish(Arc::new(7));
    let (step, _, _) = step_with_holder(&link, Some(PENDING_WARN_AFTER_POLLS), ENOUGH);
    assert_eq!(
        step,
        Step::Published {
            epoch: 3,
            polls: PENDING_WARN_AFTER_POLLS,
            start_failures: 0,
            warned: false
        }
    );
}

#[test]
fn a_holder_that_never_lets_go_starts_no_span_until_the_process_ends() {
    let link = NdiLink::new();
    link.publish(Arc::new(7));
    let (step, started, waits) = step_with_holder(&link, None, 250);
    assert_eq!(step, Step::Stopped);
    assert_eq!(started, 0, "never a span beside the living one");
    assert_eq!(waits.len(), 250);
    assert_eq!(link.current(), (2, None), "drained, nothing published");
}

#[test]
fn a_failed_start_is_retried_and_the_ports_are_awaited_before_the_publish() {
    let link = NdiLink::new();
    let tries = Cell::new(0u32);
    let ports_seen = RefCell::new(None);
    let waits = RefCell::new(Vec::new());
    let step = reinit(
        &link,
        || {
            tries.set(tries.get() + 1);
            if tries.get() < 3 {
                Err(format!("try {}", tries.get()))
            } else {
                Ok(Arc::new(9u32))
            }
        },
        || {
            *ports_seen.borrow_mut() = Some(link.current());
        },
        |d| {
            waits.borrow_mut().push(d);
            true
        },
    );
    assert_eq!(
        step,
        Step::Published {
            epoch: 2,
            polls: 0,
            start_failures: 2,
            warned: false
        }
    );
    assert_eq!(waits.into_inner(), vec![START_RETRY; 2]);
    assert_eq!(
        ports_seen.into_inner(),
        Some((1, None)),
        "the port wait runs on the drained link, before the publish"
    );
    assert_eq!(link.current(), (2, Some(Arc::new(9))));
}

#[test]
fn a_stop_during_the_start_retry_publishes_nothing() {
    let link: NdiLink<u32> = NdiLink::new();
    let step = reinit(&link, || Err("no runtime".into()), || {}, |_| false);
    assert_eq!(step, Step::Stopped);
    assert_eq!(link.current(), (1, None));
}

#[test]
fn polls_are_reported_in_ms() {
    assert_eq!(polls_ms(0), 0);
    assert_eq!(polls_ms(3), 150);
    assert_eq!(polls_ms(PENDING_WARN_AFTER_POLLS), 10_000);
}
