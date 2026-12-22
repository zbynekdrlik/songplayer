use super::*;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Try until `ready` gives something; 5 s is far beyond any of these.
fn soon<T>(mut ready: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(got) = ready() {
            return got;
        }
        assert!(started.elapsed() < Duration::from_secs(5), "never came");
        std::thread::yield_now();
    }
}

#[test]
fn results_come_in_order_and_the_rest_at_the_end() {
    let worker = Worker::start(4, |n: u32| n * 10).unwrap();
    assert_eq!(worker.push(1), Ok(true));
    assert_eq!(soon(|| worker.done().next()), 10);
    for n in 2..=4 {
        assert_eq!(worker.push(n), Ok(true));
    }
    assert_eq!(worker.finish().unwrap(), [20, 30, 40]);
}

#[test]
fn a_full_queue_refuses_and_never_waits() {
    let (started_tx, started) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let worker = Worker::start(2, move |n: u32| {
        started_tx.send(()).unwrap();
        wait.recv().unwrap();
        n
    })
    .unwrap();
    assert_eq!(worker.push(1), Ok(true));
    started.recv_timeout(Duration::from_secs(5)).unwrap(); // 1 is in work, the queue is empty
    let pushed: Vec<_> = (2..=4).map(|n| worker.push(n).unwrap()).collect();
    assert_eq!(pushed, [true, true, false]);
    for _ in 0..3 {
        go.send(()).unwrap();
    }
    assert_eq!(worker.finish().unwrap(), [1, 2, 3], "4 is lost, no other");
}

#[test]
fn a_worker_that_died_is_an_error() {
    let worker = Worker::start(1, |_: u32| -> u32 { panic!("on purpose") }).unwrap();
    worker.push(1).unwrap();
    let refused = soon(|| worker.push(2).err());
    assert_eq!(refused, "the worker died");
    assert_eq!(worker.finish().unwrap_err(), "the worker died");
}
