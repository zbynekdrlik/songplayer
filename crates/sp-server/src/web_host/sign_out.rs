//! Signing out of every page at once (#415): the browser has one profile, and
//! only its folder's end is sure to take every login with it. The client's
//! task ends the host, deletes exactly that folder and starts the next host at
//! once; the pages are loaded again.

use std::path::Path;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::timeout;
use tracing::{error, info};

use super::client::WebHost;
use super::files::remove;
use super::launch::PROFILE;

/// The host has 5 s to end by itself, its processes 5 s more.
const ANSWER_WAIT: Duration = Duration::from_secs(30);
/// Windows can keep a file of an ended process for a moment.
const TRIES: u32 = 20;
const TRY_EVERY: Duration = Duration::from_millis(250);

/// Delete the browser's profile. Nothing else is ever deleted here, whatever
/// the path is.
fn delete(profile: &Path) -> std::io::Result<bool> {
    if profile.file_name() != Some(PROFILE.as_ref()) {
        return Err(std::io::Error::other("this is not the browser's profile"));
    }
    remove(profile, TRIES, TRY_EVERY)
}

/// Who waits for it to be done.
pub(super) type Waiting = Vec<oneshot::Sender<bool>>;

/// Why the logins may still be there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotOut {
    /// The folder could not be deleted; the log says why.
    Disk,
    /// The browser is just being started or does not end; it is done after
    /// that.
    Later,
}

impl WebHost {
    /// Delete the logins of all pages.
    pub async fn sign_out(&self) -> Result<(), NotOut> {
        let (tell, told) = oneshot::channel();
        self.signing_out().push(tell);
        self.wake();
        match timeout(ANSWER_WAIT, told).await {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err(NotOut::Disk),
            Ok(Err(_)) | Err(_) => Err(NotOut::Later),
        }
    }

    pub(crate) fn wants_sign_out(&self) -> bool {
        !self.signing_out().is_empty()
    }

    /// Do it when it was asked for. No host runs.
    pub(crate) async fn delete_logins(&self, profile: &Path) {
        let waiting = std::mem::take(&mut *self.signing_out());
        if waiting.is_empty() {
            return;
        }
        let folder = profile.to_path_buf();
        let gone = tokio::task::spawn_blocking(move || delete(&folder)).await;
        let done = match gone {
            Ok(Ok(was)) => {
                info!(was, "web host: signed out of every page");
                true
            }
            Ok(Err(e)) => {
                error!(%e, "web host: the pages' logins could not be deleted");
                false
            }
            // The thread that deletes panicked.
            Err(e) => {
                error!(%e, "web host: the pages' logins could not be deleted");
                false
            }
        };
        for one in waiting {
            let _ = one.send(done);
        }
    }
}

#[cfg(test)]
#[path = "sign_out_tests.rs"]
mod tests;
