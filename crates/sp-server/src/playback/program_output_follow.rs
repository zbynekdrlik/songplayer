//! #357: `SP-program`'s sender follows the NDI runtime span (a child module
//! of `program_output.rs`; design comment 7857136813).
//!
//! The `program-output` thread serves a boundary every slot and must never
//! wait on the NDI SDK (#212's rule for the input, the same here). So, once
//! per loop pass, [`SenderFollow::step`]:
//!
//! - reads the span's epoch (an atomic load). When it moved past the one the
//!   attached sender was made on, the sender is detached WITH its async
//!   holdover and dropped on an `ndi-sender-close` thread (its drop flushes
//!   and destroys it, then the holdover goes);
//! - while no sender is attached, keeps ONE `ndi-sender-open` helper
//!   running: it blocks until a span newer than the last one is published,
//!   makes the sender on it (retrying a failed create itself) and hands it
//!   back through a channel, which a later pass takes without waiting.
//!
//! Meanwhile every boundary is served as always (VBAN, MAX, Spout, the
//! trace, the timing); only the NDI submit is skipped and counted
//! (`FrameSubmitter::skipped`). The first sender of the process is made
//! the same way.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use sp_ndi::{NdiBackend, NdiSender};
use tracing::{info, warn};

use super::ProgramOutput;
use crate::playback::submitter::{Detached, FrameSubmitter};

/// What an open helper hands back: the span's epoch and the sender made on
/// it; `None` once the process ends.
pub type Made<B> = Option<(u64, NdiSender<B>)>;

/// Blocking, on the open helper: wait for a span published after the given
/// epoch (any when `None`), make `SP-program`'s sender on it.
pub type OpenSender<B> = Arc<dyn Fn(Option<u64>) -> Made<B> + Send + Sync>;

/// The span's epoch now.
pub type EpochNow = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The open helper's thread name.
pub const OPEN_THREAD: &str = "ndi-sender-open";
/// The close helper's thread name.
pub const CLOSE_THREAD: &str = "ndi-sender-close";
/// Passes (≈ boundaries) before a helper that died is started again.
pub const OPEN_RETRY_PASSES: u32 = 150;

/// The sender's side of the span (see the module doc).
pub struct SenderFollow<B: NdiBackend> {
    epoch: EpochNow,
    open: OpenSender<B>,
    /// The epoch the ATTACHED sender was made on.
    held: Option<u64>,
    /// The epoch of the last sender made: the next open waits for a newer
    /// span.
    built: Option<u64>,
    pending: Option<Receiver<Made<B>>>,
    /// Passes still to wait before starting a helper again.
    retry_in: u32,
    /// The process ends: no new helper.
    stopped: bool,
    detaches: u64,
    attaches: u64,
}

impl<B: NdiBackend + 'static> SenderFollow<B> {
    /// Follow the span whose epoch `epoch` reads; `open` makes a sender.
    pub fn new(epoch: EpochNow, open: OpenSender<B>) -> Self {
        Self {
            epoch,
            open,
            held: None,
            built: None,
            pending: None,
            retry_in: 0,
            stopped: false,
            detaches: 0,
            attaches: 0,
        }
    }

    /// How many senders were let go / taken since the start.
    pub fn counts(&self) -> (u64, u64) {
        (self.detaches, self.attaches)
    }

    /// One pass (see the module doc); never blocks.
    pub fn step(&mut self, submitter: &mut FrameSubmitter<B>) {
        let now = (self.epoch)();
        if submitter.is_attached()
            && self.held != Some(now)
            && let Some(detached) = submitter.detach()
        {
            self.held = None;
            self.detaches += 1;
            info!(
                epoch = now,
                "program output: the NDI runtime moved on — SP-program's sender is let go off the grid thread (#357)"
            );
            close_off_grid(detached);
        }
        if submitter.is_attached() || self.stopped {
            return;
        }
        if self.pending.is_none() {
            if self.retry_in > 0 {
                self.retry_in -= 1;
                return;
            }
            self.pending = Some(spawn_open(self.open.clone(), self.built));
        }
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Ok(Some((epoch, sender))) => {
                self.pending = None;
                submitter.attach(sender);
                self.held = Some(epoch);
                self.built = Some(epoch);
                self.attaches += 1;
                info!(
                    epoch,
                    "program output: SP-program's sender is made on the current NDI span (#357)"
                );
            }
            Ok(None) => {
                self.pending = None;
                self.stopped = true;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                self.retry_in = OPEN_RETRY_PASSES;
                warn!(
                    "program output: the SP-program sender's open helper ended with no sender — trying again (#357)"
                );
            }
        }
    }
}

/// Start the open helper; its result arrives on the returned channel (a
/// helper that cannot start, or dies, leaves it disconnected).
fn spawn_open<B: NdiBackend + 'static>(
    open: OpenSender<B>,
    after: Option<u64>,
) -> Receiver<Made<B>> {
    let (tx, rx) = mpsc::sync_channel(1);
    let spawned = std::thread::Builder::new()
        .name(OPEN_THREAD.into())
        .spawn(move || {
            let made = open(after);
            // The grid may be gone (shutdown): the sender drops here then.
            let _ = tx.send(made);
        });
    if let Err(e) = spawned {
        warn!(%e, "program output: spawning the SP-program sender's open helper failed (#357)");
    }
    rx
}

/// Drop a detached sender and its holdover on a helper (inline, with a WARN,
/// when the helper cannot start).
fn close_off_grid<B: NdiBackend + 'static>(detached: Detached<B>) {
    let spawned = std::thread::Builder::new()
        .name(CLOSE_THREAD.into())
        .spawn(move || drop(detached));
    // A helper that cannot start drops the closure, and the sender with it,
    // here: inline, once.
    if let Err(e) = spawned {
        warn!(%e, "program output: spawning the close helper failed — the old sender was closed inline (#357)");
    }
}

impl<B: NdiBackend + 'static> ProgramOutput<B> {
    /// #357: follow the NDI span with `follow` (production); without one the
    /// sender given at construction stays for the output's life (tests).
    pub fn with_follow(mut self, follow: SenderFollow<B>) -> Self {
        self.follow = Some(follow);
        self
    }

    /// #357: one pass of the sender's follow (see the module doc).
    pub fn follow_ndi(&mut self) {
        if let Some(follow) = self.follow.as_mut() {
            follow.step(&mut self.submitter);
        }
    }

    /// #357: the pairs whose NDI submit was skipped (no sender attached).
    pub fn ndi_skipped(&self) -> u64 {
        self.submitter.skipped()
    }
}

#[cfg(test)]
#[path = "program_output_follow_tests.rs"]
mod tests;
