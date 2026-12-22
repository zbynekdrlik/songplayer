use super::*;
use std::sync::mpsc;

#[test]
fn results_come_in_order_and_the_rest_at_the_end() {
    let worker = Worker::start(4, |n: u32| n * 10).unwrap();
    assert_eq!(worker.push(1), Ok(true));
    let first = loop {
        if let Some(r) = worker.done().next() {
            break r;
        }
        std::thread::yield_now();
    };
    assert_eq!(first, 10);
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
    started.recv().unwrap(); // 1 is in work, the queue is empty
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
    while worker.push(2).is_ok() {
        std::thread::yield_now();
    }
    assert_eq!(worker.push(3).unwrap_err(), "the worker died");
    assert_eq!(worker.finish().unwrap_err(), "the worker died");
}
