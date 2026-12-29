//! #429 / #364: a Windows notebook (Win+K) or an Android phone casting to the
//! hall, as a sharer of the share source `-3`.
//!
//! The receiver is a program of its own, `sp-cast.exe` beside SongPlayer's
//! exe (`crates/sp-cast`): it comes back over the share's WebSocket like a
//! notebook's page, so nothing of the media passes here. This module only
//! keeps it to the settings ([`Supervisor`]) and reads what it says
//! ([`Heard`]).

#[cfg(windows)]
mod child_win;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sp_core::screen_share_airplay as shared;
use sp_core::screen_share_cast::{CastStatus, SETTING_CAST_ENABLED};
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use tracing::{info, warn};

use super::ShareShared;
use super::supervisor::{ChildStatus, Launcher, Program, Supervisor, Wanted};

/// The receiver's exe, beside SongPlayer's.
pub const CAST_EXE: &str = "sp-cast.exe";

/// It for the supervisor.
pub const CAST: Program = Program {
    tag: "cast",
    name: "sp-cast",
    args: |w| vec!["--name".into(), w.name.clone()],
};

/// What the receiver said (its `state …` lines).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Heard {
    /// It listens, or serves a cast.
    pub ready: bool,
    pub casts: u64,
    /// What ended the last cast, until the next one.
    pub ended: Option<String>,
}

impl Heard {
    pub fn line(&mut self, line: &str) {
        let Some(state) = line.strip_prefix("state ") else {
            return;
        };
        if let Some(why) = state.strip_prefix("ended: ") {
            self.ended = Some(why.to_string());
        } else if state == "listening" {
            self.ready = true;
        } else if state == "casting" {
            self.ready = true;
            self.casts += 1;
            self.ended = None;
        }
    }

    /// A new receiver starts.
    pub fn started(&mut self) {
        self.ready = false;
        self.ended = None;
    }
}

/// What the settings ask for now.
pub async fn read_wanted(pool: &SqlitePool) -> Result<Wanted, sqlx::Error> {
    use crate::db::models::get_setting;
    let get = |k| get_setting(pool, k);
    Ok(Wanted {
        enabled: shared::enabled(get(SETTING_CAST_ENABLED).await?.as_deref()),
        name: shared::name(
            get(shared::SETTING_AIRPLAY_NAME).await?.as_deref(),
            get(sp_core::config::SETTING_NODE_NAME).await?.as_deref(),
        ),
        pin: String::new(),
    })
}

/// `share.cast` from its parts.
pub fn status_of(wanted: &Wanted, child: &ChildStatus, heard: &Heard) -> CastStatus {
    CastStatus {
        enabled: wanted.enabled,
        state: child.state.to_string(),
        ready: child.state == "running" && heard.ready,
        reason: match (&child.reason, &heard.ended) {
            (Some(why), Some(said)) => Some(format!("{why} ({said})")),
            (why, said) => why.clone().or_else(|| said.clone()),
        },
        name: wanted.name.clone(),
        pid: child.pid,
        starts: child.starts,
        exits: child.exits,
        casts: heard.casts,
    }
}

/// The launcher (off Windows: one that refuses).
#[cfg_attr(test, mutants::skip)]
fn launcher(heard: Arc<Mutex<Heard>>) -> Box<dyn Launcher> {
    #[cfg(windows)]
    {
        Box::new(child_win::CastLauncher { heard })
    }
    #[cfg(not(windows))]
    {
        drop(heard);
        Box::new(super::airplay::task::Refusing(
            "the receiver runs on Windows only".into(),
        ))
    }
}

/// The task: once a second it reads the settings, keeps the receiver to them
/// and publishes `share.cast`.
#[cfg_attr(test, mutants::skip)]
pub fn spawn(pool: SqlitePool, share: Arc<ShareShared>, mut shutdown: broadcast::Receiver<()>) {
    tokio::spawn(async move {
        let heard = Arc::new(Mutex::new(Heard::default()));
        let mut launcher = launcher(heard.clone());
        let mut supervisor = Supervisor::new(CAST);
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                _ = shutdown.recv() => break,
            }
            let wanted = match read_wanted(&pool).await {
                Ok(w) => w,
                Err(e) => {
                    warn!(%e, "cast: the settings could not be read, the last ones stand");
                    continue;
                }
            };
            let now = crate::playback::fleet_shift::timeline_now_100ns();
            supervisor.step(&wanted, now, launcher.as_mut());
            let heard = heard.lock().unwrap_or_else(PoisonError::into_inner).clone();
            share.set_cast(status_of(&wanted, &supervisor.status, &heard));
        }
        supervisor.stop();
        info!("cast: stopped");
    });
}

#[cfg(test)]
#[path = "cast_tests.rs"]
mod tests;
