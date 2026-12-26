//! #364: UxPlay started on Windows — no window, the bundle's environment, at
//! once in a kill-on-close Job object (it dies with SongPlayer, as the ASIO
//! host does: `audio_host::client_win::kill_with_songplayer`), its output
//! re-logged line by line under the target `uxplay`.

use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::child::{Bundle, Launcher, MirrorWatch, Running, uxplay_env};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// A logged line is cut to this many characters.
const MAX_LINE: usize = 400;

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
        cmd.args(args)
            .current_dir(&self.bundle.root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW);
        for (k, v) in uxplay_env(&self.bundle, std::env::var_os("PATH"), &self.registry) {
            cmd.env(k, v);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("starting {} failed: {e}", exe.display()))?;
        let job = match crate::audio_host::client_win::kill_with_songplayer(&child) {
            Ok(job) => job,
            Err(why) => {
                let _ = child.kill();
                return Err(why);
            }
        };
        if let Some(out) = child.stdout.take() {
            relog(out, false, Some(MirrorWatch::new(self.mirrors.clone())));
        }
        if let Some(err) = child.stderr.take() {
            relog(err, true, None);
        }
        Ok(Box::new(WinChild { child, job }))
    }
}

/// Re-log each line UxPlay writes (a thread per pipe, ends at its close),
/// `watch` following them.
fn relog(pipe: impl std::io::Read + Send + 'static, is_err: bool, mut watch: Option<MirrorWatch>) {
    let _ = std::thread::Builder::new()
        .name("uxplay-log".into())
        .spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                if let Some(watch) = &mut watch {
                    watch.line(line.trim_end());
                }
                let line: String = line.chars().take(MAX_LINE).collect();
                if is_err {
                    tracing::warn!(target: "uxplay", "{line}");
                } else {
                    tracing::info!(target: "uxplay", "{line}");
                }
            }
        });
}

struct WinChild {
    child: Child,
    job: isize,
}

impl Running for WinChild {
    fn exited(&mut self) -> Option<String> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            Ok(None) => None,
            Err(e) => Some(format!("its state could not be read: {e}")),
        }
    }
    fn stop(&mut self) {
        // A kill only: nothing waits on the async task (the job's close in
        // `Drop` ends it too).
        let _ = self.child.kill();
    }
    fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for WinChild {
    fn drop(&mut self) {
        let _ = self.child.kill();
        // SAFETY: `job` is the Job object handle this child alone owns; its
        // close ends the process if the kill above did not.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(
                self.job as windows_sys::Win32::Foundation::HANDLE,
            );
        }
    }
}
