//! #357: `SP-program`'s sender follows the NDI runtime span (a child module
//! of `program_output.rs`; design comment 7857136813).
//!
//! The `program-output` thread serves a boundary every slot and must never
//! wait on the NDI SDK (a create or a destroy blocks for about half a second). So, once
//! per loop pass, [`ProgramOutput::follow_ndi`] asks its
//! [`SpanFollow`](crate::playback::ndi_runtime::follow::SpanFollow):
//!
//! - the span moved on: the sender is detached WITH its async holdover and
//!   dropped on an `ndi-sender-close` thread (its drop flushes and destroys
//!   it, then the holdover goes — and with its last holder the span itself);
//! - while none is attached, an `ndi-sender-open` helper waits for a newer
//!   span and makes the sender on it; the pass that finds it attaches it.
//!
//! Meanwhile every boundary is served as always (VBAN, MAX, Spout, the
//! trace, the timing); only the NDI submit is skipped and counted
//! (`FrameSubmitter::skipped`). The first sender of the process is made the
//! same way.

use sp_ndi::{NdiBackend, NdiSender};
use tracing::{info, warn};

use super::ProgramOutput;
use crate::playback::ndi_runtime::follow::SpanFollow;
use crate::playback::submitter::Detached;

/// The sender's follow of the span.
pub type SenderFollow<B> = SpanFollow<NdiSender<B>>;

/// The open helper's thread name.
pub const OPEN_THREAD: &str = "ndi-sender-open";
/// The close helper's thread name.
pub const CLOSE_THREAD: &str = "ndi-sender-close";

/// Drop a detached sender and its holdover on a helper.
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

    /// #357: one pass of the sender's follow (see the module doc); never
    /// blocks.
    pub fn follow_ndi(&mut self) {
        let Some(follow) = self.follow.as_mut() else {
            return;
        };
        if follow.must_let_go()
            && let Some(detached) = self.submitter.detach()
        {
            info!(
                "program output: the NDI runtime moved on — SP-program's sender is let go off the grid thread (#357)"
            );
            close_off_grid(detached);
        }
        if let Some(sender) = follow.poll() {
            info!("program output: SP-program's sender is made on the current NDI span (#357)");
            self.submitter.attach(sender);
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
