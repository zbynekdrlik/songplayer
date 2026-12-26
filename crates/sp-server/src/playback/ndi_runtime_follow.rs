//! #357: how a holder of NDI objects follows the runtime span without ever
//! waiting on it (design comment 7857136813). Generic over what the holder
//! builds on a span (`SP-program`'s sender, an NDI item's receive backend), so
//! the machinery is one and is tested once.
//!
//! Once per pass of its own loop a holder asks:
//!
//! - [`SpanFollow::must_let_go`]: the span's epoch moved past the one its
//!   objects were built on. The holder then drops them OFF its grid thread
//!   (each holder's own close helper);
//! - [`SpanFollow::poll`]: while it holds nothing, ONE open helper (a thread
//!   of the holder's name) blocks until a span newer than the last one is
//!   published and builds the objects on it; the pass that finds them
//!   handed back gets them, without waiting.
//!
//! A helper that ends with nothing (it died, or could not start) is started
//! again after [`OPEN_RETRY_PASSES`] passes; one that reads the end of the
//! process (`None`) is the last.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use tracing::warn;

/// The span's epoch now.
pub type EpochNow = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Blocking, on the open helper: wait for a span published after the given
/// epoch (any when `None`), build the holder's objects on it; that span's
/// epoch and the objects, `None` once the process ends.
pub type Open<T> = Arc<dyn Fn(Option<u64>) -> Option<(u64, T)> + Send + Sync>;

/// Passes (≈ boundaries) before a helper that ended with nothing is started
/// again.
pub const OPEN_RETRY_PASSES: u32 = 150;

/// One holder's follow of the span (see the module doc).
pub struct SpanFollow<T> {
    epoch: EpochNow,
    open: Open<T>,
    /// The open helper's thread name.
    thread: &'static str,
    /// The epoch the HELD objects were built on (`None` = nothing held).
    held: Option<u64>,
    /// The epoch of the last objects built: the next open waits for a newer
    /// span.
    built: Option<u64>,
    pending: Option<Receiver<Option<(u64, T)>>>,
    /// Passes still to wait before starting a helper again.
    retry_in: u32,
    /// The process ends: no new helper.
    stopped: bool,
    let_go: u64,
    taken: u64,
}

impl<T: Send + 'static> SpanFollow<T> {
    /// Follow the span whose epoch `epoch` reads; `open` builds the
    /// objects on an open helper named `thread`. Nothing held yet.
    pub fn new(epoch: EpochNow, open: Open<T>, thread: &'static str) -> Self {
        Self {
            epoch,
            open,
            thread,
            held: None,
            built: None,
            pending: None,
            retry_in: 0,
            stopped: false,
            let_go: 0,
            taken: 0,
        }
    }

    /// How many times objects were let go / taken since the start.
    pub fn counts(&self) -> (u64, u64) {
        (self.let_go, self.taken)
    }

    /// Whether objects are held.
    pub fn holds(&self) -> bool {
        self.held.is_some()
    }

    /// The held objects were built on an epoch the span has left: `true`
    /// once, and from now on nothing is held (the holder drops them off its
    /// grid thread).
    pub fn must_let_go(&mut self) -> bool {
        match self.held {
            Some(built_on) if built_on != (self.epoch)() => {
                self.held = None;
                self.let_go += 1;
                true
            }
            _ => false,
        }
    }

    /// While nothing is held: keep one open helper, and hand back what it
    /// built once it landed (held from now on). Never blocks.
    pub fn poll(&mut self) -> Option<T> {
        if self.held.is_some() || self.stopped {
            return None;
        }
        if self.pending.is_none() {
            if self.retry_in > 0 {
                self.retry_in -= 1;
                return None;
            }
            self.pending = Some(spawn_open(self.thread, self.open.clone(), self.built));
        }
        let rx = self.pending.as_ref()?;
        match rx.try_recv() {
            Ok(Some((epoch, objects))) => {
                self.pending = None;
                self.held = Some(epoch);
                self.built = Some(epoch);
                self.taken += 1;
                Some(objects)
            }
            Ok(None) => {
                self.pending = None;
                self.stopped = true;
                None
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                self.retry_in = OPEN_RETRY_PASSES;
                warn!(
                    thread = self.thread,
                    "ndi runtime: an open helper ended with nothing — starting it again later (#357)"
                );
                None
            }
        }
    }
}

/// #357: a holder on a task that may block (never a grid thread, e.g. the
/// discover task on the blocking pool). It builds its objects itself on the
/// span current at that moment (`make` reads `NdiLink::current`, it never
/// waits) and hands objects of a span the epoch has left back, to be dropped
/// where it may block.
pub struct SpanHeld<T> {
    epoch: EpochNow,
    held: Option<(u64, T)>,
}

impl<T> SpanHeld<T> {
    /// Nothing held yet.
    pub fn new(epoch: EpochNow) -> Self {
        Self { epoch, held: None }
    }

    /// Before a use: objects built on an epoch the span has left come back
    /// (the caller drops them); while nothing is held, `make` builds them
    /// on the current span (`None` while drained, retried at the next
    /// refresh).
    pub fn refresh(&mut self, make: impl FnOnce() -> Option<(u64, T)>) -> Option<T> {
        let now = (self.epoch)();
        let gone = match &self.held {
            Some((built_on, _)) if *built_on != now => self.held.take().map(|(_, t)| t),
            _ => None,
        };
        if self.held.is_none() {
            self.held = make();
        }
        gone
    }

    /// The objects held now.
    pub fn get(&self) -> Option<&T> {
        self.held.as_ref().map(|(_, t)| t)
    }
}

/// Start an open helper; its result arrives on the returned channel (a
/// helper that cannot start, or dies, leaves it disconnected).
fn spawn_open<T: Send + 'static>(
    thread: &'static str,
    open: Open<T>,
    after: Option<u64>,
) -> Receiver<Option<(u64, T)>> {
    let (tx, rx) = mpsc::sync_channel(1);
    let spawned = std::thread::Builder::new()
        .name(thread.into())
        .spawn(move || {
            let made = open(after);
            // The holder may be gone (shutdown): the objects drop here then.
            let _ = tx.send(made);
        });
    if let Err(e) = spawned {
        warn!(%e, thread, "ndi runtime: spawning an open helper failed (#357)");
    }
    rx
}

#[cfg(test)]
#[path = "ndi_runtime_follow_tests.rs"]
mod tests;
