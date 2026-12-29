//! #364: UxPlay started on Windows, in the bundle's environment
//! ([`start`]), its output followed for a running mirroring.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::child::{Bundle, MirrorWatch, uxplay_env};
use crate::screen_share::child_win::{cut, start};
use crate::screen_share::supervisor::{Launcher, Running};

pub struct WinLauncher {
    bundle: Bundle,
    registry: PathBuf,
    /// Set while a phone mirrors.
    mirrors: Arc<AtomicBool>,
}

impl WinLauncher {
    pub fn new(bundle: Bundle, tools_dir: &Path, mirrors: Arc<AtomicBool>) -> Self {
        Self {
            bundle,
            mirrors,
            registry: tools_dir.join("uxplay").join("gst-registry.bin"),
        }
    }
}

impl Launcher for WinLauncher {
    fn launch(&mut self, args: &[String]) -> Result<Box<dyn Running>, String> {
        let exe = self.bundle.exe();
        if !exe.is_file() {
            return Err(format!("{} is missing", exe.display()));
        }
        let mut cmd = Command::new(&exe);
        cmd.args(args).current_dir(&self.bundle.root);
        for (k, v) in uxplay_env(&self.bundle, std::env::var_os("PATH"), &self.registry) {
            cmd.env(k, v);
        }
        let mut watch = MirrorWatch::new(self.mirrors.clone());
        start(cmd, "uxplay", move |line| {
            watch.line(line);
            tracing::info!(target: "uxplay", "{}", cut(line));
        })
    }
}
