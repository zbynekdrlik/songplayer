//! #357: the process's NDI runtime span as every holder of NDI objects sees
//! it (design comment 7857136813).
//!
//! [`NdiLink`] holds the current span (`sp_ndi::NdiRuntime` in production, a
//! fake in tests) and an EPOCH that grows at every change: a [`drain`]
//! (the span let go, none current) and a [`publish`] (a new span current).
//! A holder keeps the epoch of the span it built its objects on and reads
//! [`epoch`] once per boundary (an atomic load); a different value means:
//! drop your objects (off any grid thread), then build them again on the
//! span a helper gets from [`wait_runtime`].
//!
//! The link itself never keeps a drained span alive: [`drain`] hands back
//! only a `Weak`, so the supervisor sees the span die once the LAST holder
//! let go (its drop is `NDIlib_destroy`).
//!
//! [`drain`]: NdiLink::drain
//! [`publish`]: NdiLink::publish
//! [`epoch`]: NdiLink::epoch
//! [`wait_runtime`]: NdiLink::wait_runtime

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};

/// The current NDI runtime span and its epoch (see the module doc).
pub struct NdiLink<R> {
    epoch: AtomicU64,
    current: Mutex<Option<Arc<R>>>,
    changed: Condvar,
    stopped: AtomicBool,
}

impl<R> Default for NdiLink<R> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R> NdiLink<R> {
    /// No span yet, epoch 0.
    pub fn new() -> Self {
        Self {
            epoch: AtomicU64::new(0),
            current: Mutex::new(None),
            changed: Condvar::new(),
            stopped: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Arc<R>>> {
        self.current.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The epoch now: a holder whose objects were built on another epoch
    /// must let them go.
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    /// The epoch and the span current at it (`None` while drained).
    pub fn current(&self) -> (u64, Option<Arc<R>>) {
        let current = self.lock();
        (self.epoch(), current.clone())
    }

    /// Let the current span go: the epoch moves on and no span is current.
    /// The old span (if any) comes back as a `Weak`, dead once its last
    /// holder let go.
    pub fn drain(&self) -> Option<Weak<R>> {
        let mut current = self.lock();
        let old = current.take();
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.changed.notify_all();
        old.as_ref().map(Arc::downgrade)
    }

    /// Make `runtime` current; the new epoch. Every waiter wakes.
    pub fn publish(&self, runtime: Arc<R>) -> u64 {
        let mut current = self.lock();
        *current = Some(runtime);
        let epoch = self.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        self.changed.notify_all();
        epoch
    }

    /// Block until a span is current at an epoch after `after` (any epoch
    /// when `None`): that epoch and the span. `None` once [`stop`] was
    /// called.
    ///
    /// [`stop`]: NdiLink::stop
    pub fn wait_runtime(&self, after: Option<u64>) -> Option<(u64, Arc<R>)> {
        let mut current = self.lock();
        loop {
            if self.stopped.load(Ordering::Acquire) {
                return None;
            }
            let epoch = self.epoch();
            if let Some(runtime) = current.as_ref()
                && after.is_none_or(|a| epoch > a)
            {
                return Some((epoch, runtime.clone()));
            }
            current = self
                .changed
                .wait(current)
                .unwrap_or_else(|p| p.into_inner());
        }
    }

    /// The process ends: every [`wait_runtime`] returns `None`, now and
    /// later.
    ///
    /// [`wait_runtime`]: NdiLink::wait_runtime
    pub fn stop(&self) {
        let _current = self.lock();
        self.stopped.store(true, Ordering::Release);
        self.changed.notify_all();
    }
}

#[cfg(test)]
#[path = "ndi_runtime_link_tests.rs"]
mod tests;
