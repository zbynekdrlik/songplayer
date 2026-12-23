//! #357: one initialized span = one `NDIlib_initialize` and exactly one
//! `NDIlib_destroy`, at its drop; a failed initialize destroys nothing; a
//! new span after the old one's drop is a re-init.
//!
//! The fakes record into ONE process-wide log, so every test here holds
//! `SERIAL` and starts from an empty log. No other test may call them.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::Initialized;
use crate::error::NdiError;

static SERIAL: Mutex<()> = Mutex::new(());
static LOG: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
static INIT_OK: AtomicBool = AtomicBool::new(true);

// Never panic in a fake: unwinding out of `extern "C"` aborts the binary.
unsafe extern "C" fn fake_initialize() -> bool {
    if let Ok(mut log) = LOG.lock() {
        log.push("initialize");
    }
    INIT_OK.load(Ordering::SeqCst)
}

unsafe extern "C" fn fake_destroy() {
    if let Ok(mut log) = LOG.lock() {
        log.push("destroy");
    }
}

/// Hold the serial lock, clear the log, set whether initialize succeeds.
fn fresh(init_ok: bool) -> std::sync::MutexGuard<'static, ()> {
    let guard = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    LOG.lock().unwrap_or_else(|p| p.into_inner()).clear();
    INIT_OK.store(init_ok, Ordering::SeqCst);
    guard
}

fn log() -> Vec<&'static str> {
    LOG.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

#[test]
fn a_span_initializes_once_and_destroys_only_at_its_drop() {
    let _serial = fresh(true);
    let span = Initialized::begin(fake_initialize, fake_destroy).expect("initialize succeeds");
    assert_eq!(
        log(),
        ["initialize"],
        "nothing destroyed while the span lives"
    );
    drop(span);
    assert_eq!(log(), ["initialize", "destroy"], "one destroy at the drop");
}

#[test]
fn a_failed_initialize_is_init_failed_and_destroys_nothing() {
    let _serial = fresh(false);
    let result = Initialized::begin(fake_initialize, fake_destroy);
    assert!(
        matches!(result, Err(NdiError::InitFailed)),
        "a false initialize is InitFailed"
    );
    drop(result);
    assert_eq!(log(), ["initialize"], "no destroy without an initialize");
}

#[test]
fn a_re_init_is_the_old_span_destroyed_then_a_new_one_initialized() {
    let _serial = fresh(true);
    let first = Initialized::begin(fake_initialize, fake_destroy).expect("first span");
    drop(first);
    let second = Initialized::begin(fake_initialize, fake_destroy).expect("second span");
    assert_eq!(log(), ["initialize", "destroy", "initialize"]);
    drop(second);
    assert_eq!(
        log(),
        ["initialize", "destroy", "initialize", "destroy"],
        "each span destroys once"
    );
}
