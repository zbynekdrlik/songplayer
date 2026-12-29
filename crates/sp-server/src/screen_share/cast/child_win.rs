//! #429: `sp-cast.exe` started on Windows.

use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{CAST_EXE, Heard};
use crate::audio_host::launch::missing_exe;
use crate::screen_share::child_win::{cut, start};
use crate::screen_share::supervisor::{Launcher, Running};

pub struct CastLauncher {
    pub heard: Arc<Mutex<Heard>>,
}

impl Launcher for CastLauncher {
    fn launch(&mut self, args: &[String]) -> Result<Box<dyn Running>, String> {
        let me = std::env::current_exe().map_err(|e| format!("SongPlayer's own path: {e}"))?;
        let exe = me.with_file_name(CAST_EXE);
        if !exe.is_file() {
            return Err(missing_exe(&exe));
        }
        lock(&self.heard).started();
        let mut cmd = Command::new(&exe);
        cmd.args(args);
        let heard = self.heard.clone();
        start(cmd, "sp-cast", move |line| {
            lock(&heard).line(line);
            tracing::info!(target: "cast", "{}", cut(line));
        })
    }
}

fn lock(heard: &Mutex<Heard>) -> MutexGuard<'_, Heard> {
    heard.lock().unwrap_or_else(PoisonError::into_inner)
}
