//! #364 / #429: a receiver program started on Windows — no window, at once in
//! a kill-on-close Job object (it dies with SongPlayer, as the ASIO host does:
//! `audio_host::client_win::kill_with_songplayer`), its output read line by
//! line.

use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};

use super::supervisor::Running;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// A logged line is cut to this many characters.
const MAX_LINE: usize = 400;

/// A line cut for the log.
pub fn cut(line: &str) -> String {
    line.chars().take(MAX_LINE).collect()
}

/// Start `cmd`: each line of its output goes to `on_line`, its errors to the
/// log under `name`.
pub fn start(
    mut cmd: Command,
    name: &'static str,
    on_line: impl FnMut(&str) + Send + 'static,
) -> Result<Box<dyn Running>, String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("starting {} failed: {e}", cmd.get_program().display()))?;
    let job = match crate::audio_host::client_win::kill_with_songplayer(&child) {
        Ok(job) => job,
        Err(why) => {
            let _ = child.kill();
            return Err(why);
        }
    };
    if let Some(out) = child.stdout.take() {
        follow(name, out, on_line);
    }
    if let Some(err) = child.stderr.take() {
        follow(name, err, move |line| {
            tracing::warn!(target: "share_receiver", program = name, "{}", cut(line));
        });
    }
    Ok(Box::new(WinChild { child, job }))
}

/// Hand on each line the program writes (a thread per pipe, ends at its
/// close).
fn follow(
    name: &str,
    pipe: impl std::io::Read + Send + 'static,
    mut on_line: impl FnMut(&str) + Send + 'static,
) {
    let _ = std::thread::Builder::new()
        .name(format!("{name}-log"))
        .spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                on_line(line.trim_end());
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
