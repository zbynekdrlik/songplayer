//! #357: one re-init of the NDI runtime, the `ndi-runtime` supervisor's step
//! (design comment 7857136813), generic over the span so it is tested with a
//! fake one.
//!
//! 1. [`NdiLink::drain`]: the epoch moves on, every holder lets its objects
//!    go (off its grid thread);
//! 2. wait until the old span is DEAD, i.e. its last holder dropped it and
//!    so called `NDIlib_destroy`. A new span never starts while the old one
//!    lives: two `SP-program` senders would exist (#60's same-name trap).
//!    Past [`PENDING_WARN_AFTER_POLLS`] one WARN says how many holders still
//!    keep it; the wait goes on;
//! 3. start the new span (`NDIlib_initialize`: it binds the PC's addresses
//!    of this moment), a failure retried every [`START_RETRY`];
//! 4. wait until SP-program's port is free again, so its sender gets the
//!    port its receivers reconnect to (#196);
//! 5. [`NdiLink::publish`]: the holders build their objects on it.
//!
//! The process's first start is the same step with nothing to drain.

use std::sync::Arc;
use std::time::Duration;

use tracing::{info, warn};

use super::link::NdiLink;

/// How often the supervisor looks whether the old span is gone.
pub const GONE_POLL: Duration = Duration::from_millis(50);
/// After this many looks (10 s) with the old span alive, one WARN.
pub const PENDING_WARN_AFTER_POLLS: u32 = 200;
/// How long after a failed start the next one runs.
pub const START_RETRY: Duration = Duration::from_secs(5);

/// What one step did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The new span is current at `epoch`, after `polls` looks for the old
    /// span's end and `start_failures` failed starts; `warned` = the old
    /// span outlived [`PENDING_WARN_AFTER_POLLS`] looks.
    Published {
        epoch: u64,
        polls: u32,
        start_failures: u32,
        warned: bool,
    },
    /// `wait` said stop (the process ends) before a span was published.
    Stopped,
}

/// One re-init (see the module doc). `start` makes a new span; `ports_free`
/// waits until SP-program's port is free; `wait(d)` sleeps `d` and answers
/// `false` once the process ends.
pub fn reinit<R>(
    link: &NdiLink<R>,
    mut start: impl FnMut() -> Result<Arc<R>, String>,
    mut ports_free: impl FnMut(),
    mut wait: impl FnMut(Duration) -> bool,
) -> Step {
    let old = link.drain();
    let mut polls = 0u32;
    let mut warned = false;
    if let Some(old) = old {
        while old.strong_count() > 0 {
            if polls == PENDING_WARN_AFTER_POLLS {
                warn!(
                    holders = old.strong_count(),
                    waited_ms = polls_ms(polls),
                    "ndi runtime: the old span still has holders — no new span until they let go (#357)"
                );
                warned = true;
            }
            if !wait(GONE_POLL) {
                return Step::Stopped;
            }
            polls += 1;
        }
    }
    let mut start_failures = 0u32;
    let runtime = loop {
        match start() {
            Ok(runtime) => break runtime,
            Err(e) => {
                start_failures += 1;
                warn!(%e, start_failures, "ndi runtime: starting a new span failed — retrying (#357)");
                if !wait(START_RETRY) {
                    return Step::Stopped;
                }
            }
        }
    };
    ports_free();
    let epoch = link.publish(runtime);
    info!(
        epoch,
        waited_ms = polls_ms(polls),
        start_failures,
        "ndi runtime: a new span is current — its holders build on it (#357)"
    );
    Step::Published {
        epoch,
        polls,
        start_failures,
        warned,
    }
}

/// `polls` looks in ms.
fn polls_ms(polls: u32) -> u64 {
    u64::from(polls) * GONE_POLL.as_millis() as u64
}

#[cfg(test)]
#[path = "ndi_runtime_step_tests.rs"]
mod tests;
