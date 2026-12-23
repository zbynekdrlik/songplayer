//! The app's exit waits for the tasks that still have something to put back
//! once they were told to stop, each at most its own bound: the node's HTTPS
//! (#404, a certificate attempt's challenge record in the DNS) and the GPU's
//! clocks (#317, freed for the driver).

use std::time::Duration;

use tokio::task::JoinHandle;
use tracing::warn;

/// Waits, at most `bound`, until `task`, which was told to stop, has ended
/// (a panic ends it too); whether it ended in time. `name` names it in the
/// WARN of one that did not: the process ends anyway.
pub async fn wait_ended(name: &str, task: JoinHandle<()>, bound: Duration) -> bool {
    match tokio::time::timeout(bound, task).await {
        Ok(_) => true,
        Err(_) => {
            warn!(
                bound_s = bound.as_secs(),
                "{name}: not stopped in time - the process ends anyway"
            );
            false
        }
    }
}

#[cfg(test)]
#[path = "exit_wait_tests.rs"]
mod tests;
