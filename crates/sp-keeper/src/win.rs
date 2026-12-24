//! The keeper's Windows calls. Not compiled on the Linux mutation runner;
//! `win_tests.rs` runs them against real processes on the Windows job, and
//! `scripts/keeper-e2e.ps1` runs the shipped exes.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sp_core::crash_restarts::CrashEnd;
use windows_sys::Win32::Foundation::{FILETIME, HANDLE, SYSTEMTIME, WAIT_OBJECT_0};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateEventW, EVENT_MODIFY_STATE, GetCurrentProcess, GetExitCodeProcess,
    GetProcessTimes, INFINITE, NORMAL_PRIORITY_CLASS, OpenEventW, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, SetEvent,
    TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};

use crate::args::{Watch, restarted_args};
use crate::policy::{Ended, another_runs, life};
use crate::run::{System, keep};
use crate::{APP_EXE, HELPERS, KEEPER_EXE, logfile, record};

/// The event a keeper holds for the process it watches; set = that process's
/// end is planned.
fn event_name(pid: u32) -> Vec<u16> {
    let name = format!("Local\\media.newlevel.songplayer.planned-end.{pid}");
    std::ffi::OsStr::new(&name)
        .encode_wide()
        .chain([0])
        .collect()
}

/// `handle` owned, or Windows' last error.
fn owned(handle: HANDLE, what: &str) -> Result<OwnedHandle, String> {
    if handle.is_null() || handle as isize == -1 {
        Err(format!("{what}: {}", std::io::Error::last_os_error()))
    } else {
        // SAFETY: a valid handle just opened by the caller, owned by nobody.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }
}

fn open_event(pid: u32) -> Result<OwnedHandle, String> {
    let name = event_name(pid);
    // SAFETY: a NUL-terminated name that lives through the call.
    owned(
        unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) },
        "the keeper's event",
    )
}

/// Whether a keeper watches process `pid`.
pub fn kept(pid: u32) -> bool {
    open_event(pid).is_ok()
}

/// Tells the keeper of process `pid` that its end is planned; false when it
/// has none.
pub fn announce_planned_end(pid: u32) -> bool {
    open_event(pid).is_ok_and(|event| {
        // SAFETY: an open event handle with the right to set it.
        unsafe { SetEvent(event.as_raw_handle()) != 0 }
    })
}

/// A process's creation and exit FILETIMEs (exit = 0 while it runs).
fn times(process: HANDLE) -> Result<(u64, u64), String> {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: a process handle with query rights and four valid outputs.
    let ok = unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) };
    if ok == 0 {
        return Err(format!(
            "the process times: {}",
            std::io::Error::last_os_error()
        ));
    }
    let whole = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) + u64::from(t.dwLowDateTime);
    Ok((whole(created), whole(exited)))
}

/// Starts this process's keeper: no window, normal priority, nothing shared.
pub fn start_keeper(data_dir: &Path, run: i64) -> Result<(), String> {
    // SAFETY: the pseudo handle of this process needs no closing.
    let (created, _) = times(unsafe { GetCurrentProcess() })?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let keeper = exe.with_file_name(KEEPER_EXE);
    let watch = Watch {
        pid: std::process::id(),
        created,
        data_dir: data_dir.to_path_buf(),
        run,
    };
    quiet(
        Command::new(&keeper)
            .args(watch.to_args())
            .current_dir(data_dir),
    )
    .spawn()
    .map(drop)
    .map_err(|e| format!("{}: {e}", keeper.display()))
}

fn quiet(command: &mut Command) -> &mut Command {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS)
}

/// The app's process, and its event.
pub struct App {
    pid: u32,
    process: Result<OwnedHandle, String>,
    event: Result<OwnedHandle, String>,
}

impl App {
    /// Process `pid`, if it is still the one created at `created` (when
    /// given).
    pub fn open(pid: u32, created: Option<u64>) -> Self {
        let name = event_name(pid);
        // SAFETY: default security, manual reset, not set, a NUL-terminated
        // name that lives through the call.
        let event = owned(
            unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) },
            "the planned-end event",
        );
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        // SAFETY: opens a process by id; the result is checked.
        let process = owned(unsafe { OpenProcess(access, 0, pid) }, "the app's process").and_then(
            |process| match created {
                Some(created) if times(process.as_raw_handle())?.0 != created => {
                    Err("the app's process has ended before it was watched".to_string())
                }
                _ => Ok(process),
            },
        );
        Self {
            pid,
            process,
            event,
        }
    }

    /// Waits until the process has ended.
    pub fn wait(&self) -> Result<Ended, String> {
        let process = self.process.as_ref().map_err(Clone::clone)?.as_raw_handle();
        // SAFETY: an open process handle with SYNCHRONIZE.
        if unsafe { WaitForSingleObject(process, INFINITE) } != WAIT_OBJECT_0 {
            return Err(format!(
                "the wait for the app: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut code = 0u32;
        // SAFETY: an open process handle with query rights, a valid output.
        let exit_code = (unsafe { GetExitCodeProcess(process, &mut code) } != 0).then_some(code);
        let (created, exited) = times(process)?;
        let (at_ms, ran_s) = life(created, exited);
        let planned = self.event.as_ref().is_ok_and(|event| {
            // SAFETY: an open event handle; a zero wait only reads it.
            unsafe { WaitForSingleObject(event.as_raw_handle(), 0) == WAIT_OBJECT_0 }
        });
        Ok(Ended {
            exit_code,
            planned,
            at_ms,
            ran_s,
        })
    }
}

/// Every running process whose exe is one of `images`: its id and exe name.
fn running(images: &[&str]) -> Result<Vec<(u32, String)>, String> {
    // SAFETY: takes no pointer; the result is checked.
    let snapshot = owned(
        unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) },
        "the process list",
    )?;
    // SAFETY: a plain C struct for which all zeroes is valid.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut found = Vec::new();
    // SAFETY: an open snapshot and an entry whose size is set.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    if more == 0 {
        return Err(format!(
            "the process list: {}",
            std::io::Error::last_os_error()
        ));
    }
    while more != 0 {
        let name = &entry.szExeFile;
        let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        let name = String::from_utf16_lossy(&name[..len]);
        if images.iter().any(|i| i.eq_ignore_ascii_case(&name)) {
            found.push((entry.th32ProcessID, name));
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    Ok(found)
}

struct Pc {
    exe: PathBuf,
    data_dir: PathBuf,
    run: i64,
    /// The app watched last, once it was seen to end.
    ended: Option<u32>,
}

impl System for Pc {
    type App = App;

    fn wait_end(&mut self, app: App) -> Ended {
        if let Err(e) = &app.event {
            self.log(&format!("{e}: a planned end cannot be told apart"));
        }
        let ended = app.wait();
        // Not seen to end: it counts as running while it is listed.
        self.ended = ended.is_ok().then_some(app.pid);
        ended.unwrap_or_else(|e| {
            self.log(&e);
            Ended {
                exit_code: None,
                planned: false,
                at_ms: self.now_ms(),
                ran_s: 0,
            }
        })
    }

    fn logging_off(&mut self) -> bool {
        // SAFETY: takes no pointer.
        unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
    }

    fn app_runs(&mut self) -> bool {
        match running(&[APP_EXE]) {
            Ok(apps) => {
                let listed: Vec<u32> = apps.iter().map(|(pid, _)| *pid).collect();
                another_runs(&listed, self.ended)
            }
            Err(e) => {
                self.log(&e);
                false
            }
        }
    }

    fn helpers(&mut self) -> Result<Vec<String>, String> {
        let helpers = running(&HELPERS)?;
        Ok(helpers
            .into_iter()
            .map(|(pid, name)| format!("{name} ({pid})"))
            .collect())
    }

    fn end_helpers(&mut self) {
        for (pid, name) in running(&HELPERS).unwrap_or_default() {
            // SAFETY: opens a process by id; the result is checked.
            let ended = owned(unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) }, &name).and_then(
                |process| {
                    // SAFETY: an open handle with the right to terminate.
                    if unsafe { TerminateProcess(process.as_raw_handle(), 1) } == 0 {
                        Err(format!("{name}: {}", std::io::Error::last_os_error()))
                    } else {
                        Ok(())
                    }
                },
            );
            if let Err(e) = ended {
                self.log(&format!("could not be ended: {e}"));
            }
        }
    }

    fn start(&mut self, streak: u32, unrecorded: bool) -> Result<App, String> {
        let mut command = Command::new(&self.exe);
        command.args(restarted_args(streak, self.run, unrecorded));
        if let Some(dir) = self.exe.parent() {
            command.current_dir(dir);
        }
        let child = quiet(&mut command)
            .spawn()
            .map_err(|e| format!("{}: {e}", self.exe.display()))?;
        // `child`'s own handle keeps the id from being used again meanwhile.
        Ok(App::open(child.id(), None))
    }

    fn sleep_1s(&mut self) {
        std::thread::sleep(Duration::from_secs(1));
    }

    fn now_ms(&mut self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64)
    }

    fn record(&mut self, end: CrashEnd) -> bool {
        let kept = record::append(&record::path_in(&self.data_dir), end);
        if let Err(e) = &kept {
            self.log(&format!("the record of crashes: {e}"));
        }
        kept.is_ok()
    }

    fn log(&mut self, line: &str) {
        // SAFETY: a plain C struct for which all zeroes is valid.
        let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
        // SAFETY: a valid output.
        unsafe { GetLocalTime(&mut t) };
        let line = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} [{}] {line}",
            t.wYear,
            t.wMonth,
            t.wDay,
            t.wHour,
            t.wMinute,
            t.wSecond,
            t.wMilliseconds,
            std::process::id(),
        );
        // A log that cannot be written has nowhere to be told.
        let _ = logfile::append(&self.data_dir.join("sp-keeper.log"), &line);
    }
}

/// The keeper process: watches until its work is over.
pub fn run(watch: &Watch) -> i32 {
    let app = App::open(watch.pid, Some(watch.created));
    let Ok(exe) = std::env::current_exe() else {
        return 1;
    };
    let mut pc = Pc {
        exe: exe.with_file_name(APP_EXE),
        data_dir: watch.data_dir.clone(),
        run: watch.run,
        ended: None,
    };
    pc.log(&format!("watching the app, process {}", watch.pid));
    keep(&mut pc, app);
    0
}

#[cfg(test)]
#[path = "win_tests.rs"]
mod tests;
