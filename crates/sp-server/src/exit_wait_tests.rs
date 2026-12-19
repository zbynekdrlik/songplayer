//! The bounded wait of the app's exit.

use std::time::Duration;

use super::wait_ended;
use crate::test_log::{Captured, capturing};

const BOUND: Duration = Duration::from_secs(6);

#[tokio::test(start_paused = true)]
async fn a_task_that_hangs_is_waited_for_no_longer_than_the_bound_and_named() {
    let log = Captured::default();
    let _guard = tracing::subscriber::set_default(capturing(&log));
    let from = tokio::time::Instant::now();
    let hung = tokio::spawn(std::future::pending::<()>());
    assert!(!wait_ended("https", hung, BOUND).await);
    assert_eq!(from.elapsed().as_secs(), BOUND.as_secs());
    let told = log.lines_with(" WARN ");
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("https: not stopped in time"), "{told:?}");
    assert!(told[0].contains("bound_s=6"), "{told:?}");
}

#[tokio::test(start_paused = true)]
async fn a_task_that_ends_is_waited_for_and_says_nothing() {
    let log = Captured::default();
    let _guard = tracing::subscriber::set_default(capturing(&log));
    let from = tokio::time::Instant::now();
    let slow = tokio::spawn(tokio::time::sleep(Duration::from_secs(5)));
    assert!(wait_ended("gpu clocks", slow, BOUND).await);
    assert_eq!(from.elapsed().as_secs(), 5);
    assert!(log.lines_with(" WARN ").is_empty());
}

/// A task that panicked put nothing back any more, but it has ended: the
/// exit does not wait for it.
#[tokio::test(start_paused = true)]
async fn a_task_that_panicked_has_ended() {
    let panicked = tokio::spawn(async { panic!("the test's own panic") });
    assert!(wait_ended("https", panicked, BOUND).await);
}
