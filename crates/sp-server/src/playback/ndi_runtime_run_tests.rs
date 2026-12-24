//! #357: the supervisor's control (requests, sleep, stop, status) and its
//! loop over a fake span: the first span at once, one re-init per request
//! (several waiting requests are one), the status after each, the stop.

use std::net::Ipv4Addr;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{RuntimeControl, RuntimeStatus, supervise};
use crate::playback::ndi_runtime::link::NdiLink;
use crate::playback::ndi_runtime::open::LibraryStatus;

/// Well under a mutant's timeout.
const BOUND: Duration = Duration::from_secs(5);

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < BOUND, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_new_control_is_starting_and_takes_requests() {
    let control = RuntimeControl::new();
    assert_eq!(
        control.status(),
        RuntimeStatus {
            state: "starting",
            ..RuntimeStatus::default()
        }
    );
    assert!(control.request("a"));
    assert!(control.request("b"), "a second request is taken too");
    assert_eq!(
        control.wait_request(),
        Some("a".to_string()),
        "waiting requests are one, the first reason kept"
    );
    let default = RuntimeControl::default();
    assert_eq!(default.status().state, "starting");
}

#[test]
fn a_stopped_control_takes_no_request_and_ends_every_wait() {
    let control = Arc::new(RuntimeControl::new());
    let (tx, rx) = mpsc::channel();
    let waiter = control.clone();
    let _t = std::thread::spawn(move || tx.send(waiter.wait_request()));
    assert!(
        rx.recv_timeout(Duration::from_millis(200)).is_err(),
        "no request yet"
    );
    control.stop();
    assert_eq!(rx.recv_timeout(BOUND).unwrap(), None);
    assert!(!control.request("late"), "no request after the stop");
    assert_eq!(control.wait_request(), None);
    assert!(
        !control.sleep(Duration::from_secs(60)),
        "a sleep ends at once"
    );
}

#[test]
fn a_sleep_runs_its_time_unless_stopped() {
    let control = Arc::new(RuntimeControl::new());
    let start = Instant::now();
    assert!(control.sleep(Duration::from_millis(20)));
    assert!(start.elapsed() >= Duration::from_millis(20), "it slept");
    let (tx, rx) = mpsc::channel();
    let sleeper = control.clone();
    let _t = std::thread::spawn(move || tx.send(sleeper.sleep(Duration::from_secs(60))));
    assert!(
        rx.recv_timeout(Duration::from_millis(100)).is_err(),
        "still sleeping"
    );
    control.stop();
    assert!(!rx.recv_timeout(BOUND).unwrap(), "woken by the stop");
}

#[test]
fn a_request_wakes_a_waiting_supervisor() {
    let control = Arc::new(RuntimeControl::new());
    let (tx, rx) = mpsc::channel();
    let waiter = control.clone();
    let _t = std::thread::spawn(move || tx.send(waiter.wait_request()));
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    assert!(control.request("api"));
    assert_eq!(rx.recv_timeout(BOUND).unwrap(), Some("api".to_string()));
}

/// The supervisor over a fake span on its own thread; `starts` counts every
/// start.
struct Running {
    link: Arc<NdiLink<u32>>,
    control: Arc<RuntimeControl>,
    starts: Arc<Mutex<u32>>,
    ports: Arc<Mutex<u32>>,
    done: mpsc::Receiver<()>,
}

fn run() -> Running {
    let link = Arc::new(NdiLink::new());
    let control = Arc::new(RuntimeControl::new());
    let starts = Arc::new(Mutex::new(0));
    let ports = Arc::new(Mutex::new(0));
    let (tx, done) = mpsc::channel();
    {
        let (link, control, starts, ports) =
            (link.clone(), control.clone(), starts.clone(), ports.clone());
        std::thread::spawn(move || {
            supervise(
                &link,
                &control,
                || None,
                || {
                    let mut s = starts.lock().unwrap();
                    *s += 1;
                    Ok(Arc::new(*s))
                },
                || *ports.lock().unwrap() += 1,
                |d| control.sleep(d),
            );
            let _ = tx.send(());
        });
    }
    Running {
        link,
        control,
        starts,
        ports,
        done,
    }
}

#[test]
fn the_supervisor_starts_the_first_span_at_once_then_one_per_request() {
    let r = run();
    wait_for("the first span", || r.control.status().state == "running");
    assert_eq!(
        r.control.status(),
        RuntimeStatus {
            state: "running",
            epoch: 2,
            reinits: 0,
            last_reason: None,
            last_gap_ms: None,
            start_failures: 0,
            bound: vec![],
            library: LibraryStatus::default(),
        },
        "the first span is no re-init"
    );
    assert_eq!(r.link.current(), (2, Some(Arc::new(1))));
    assert!(r.control.request("api"));
    wait_for("the re-init", || r.control.status().reinits == 1);
    let status = r.control.status();
    assert_eq!(status.state, "running");
    assert_eq!(status.epoch, 4);
    assert_eq!(status.last_reason.as_deref(), Some("api"));
    assert!(status.last_gap_ms.is_some());
    assert_eq!(r.link.current(), (4, Some(Arc::new(2))));
    assert_eq!(
        *r.starts.lock().unwrap(),
        2,
        "the first span, then the re-init's"
    );
    assert_eq!(
        *r.ports.lock().unwrap(),
        2,
        "the port wait before each publish"
    );
    r.control.stop();
    r.done
        .recv_timeout(BOUND)
        .expect("the supervisor ends at the stop");
    assert_eq!(r.control.status().state, "stopped");
}

#[test]
fn the_supervisor_counts_failed_starts_and_ends_on_a_stop_while_it_waits() {
    let link: Arc<NdiLink<u32>> = Arc::new(NdiLink::new());
    let control = Arc::new(RuntimeControl::new());
    let (tx, done) = mpsc::channel();
    {
        let (link, control) = (link.clone(), control.clone());
        std::thread::spawn(move || {
            let mut tries = 0;
            supervise(
                &link,
                &control,
                || None,
                || {
                    tries += 1;
                    if tries < 2 {
                        Err("no runtime yet".into())
                    } else {
                        Ok(Arc::new(9))
                    }
                },
                || {},
                |d| control.sleep(d),
            );
            let _ = tx.send(());
        });
    }
    // The failed start waits START_RETRY (5 s) in `sleep`: stop it there. It
    // is counted by then, not only once a start works.
    wait_for("the first start failed", || {
        let status = control.status();
        status.state == "starting" && status.start_failures == 1 && link.epoch() == 1
    });
    control.stop();
    done.recv_timeout(BOUND)
        .expect("ended by the stop during the retry wait");
    assert_eq!(control.status().state, "stopped");
    assert_eq!(link.current(), (1, None), "nothing published");
}

#[test]
fn failed_starts_are_counted_into_the_status() {
    let link: Arc<NdiLink<u32>> = Arc::new(NdiLink::new());
    let control = RuntimeControl::new();
    control.stop(); // the loop ends after the first step
    let mut tries = 0;
    let mut sleeps = Vec::new();
    supervise(
        &link,
        &control,
        || None,
        || {
            tries += 1;
            if tries < 3 {
                Err(format!("try {tries}"))
            } else {
                Ok(Arc::new(9))
            }
        },
        || {},
        |d| {
            sleeps.push(d);
            true // the retry at once
        },
    );
    assert_eq!(sleeps.len(), 2, "one wait per failed start");
    assert_eq!(link.current(), (2, Some(Arc::new(9))));
    let status = control.status();
    assert_eq!(status.start_failures, 2);
    assert_eq!(status.epoch, 2);
    assert_eq!(status.state, "stopped", "then the stop ends the loop");
}

#[test]
fn the_addresses_are_read_before_every_start_and_the_last_read_is_the_span_s() {
    let link: Arc<NdiLink<u32>> = Arc::new(NdiLink::new());
    let control = RuntimeControl::new();
    control.stop(); // the loop ends after the first step
    let order = std::cell::RefCell::new(Vec::new());
    let ip = |last| Ipv4Addr::new(10, 77, 9, last);
    supervise(
        &link,
        &control,
        || {
            order.borrow_mut().push("read");
            let reads = order.borrow().iter().filter(|o| **o == "read").count();
            Some([ip(u8::try_from(reads).unwrap())].into())
        },
        || {
            order.borrow_mut().push("start");
            if order.borrow().len() < 4 {
                Err("the first start fails".into())
            } else {
                Ok(Arc::new(9))
            }
        },
        || order.borrow_mut().push("ports"),
        |_| true,
    );
    assert_eq!(
        *order.borrow(),
        ["read", "start", "read", "start", "ports"],
        "a read right before each start"
    );
    assert_eq!(control.status().bound, vec![ip(2)], "the second read");
}
