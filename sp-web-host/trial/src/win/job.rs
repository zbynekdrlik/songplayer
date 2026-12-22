//! A process that runs inside a Job object from its first instruction: it and
//! everything it starts keep below-normal priority, share one memory limit,
//! and end when the job is closed, however the starter ended.

use std::ffi::{OsStr, c_void};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PRIORITY_CLASS,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessW,
    GetExitCodeProcess, PROCESS_INFORMATION, ResumeThread, STARTUPINFOW, TerminateProcess,
    WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use super::Owned;

/// The most processes one look lists.
const MAX_PROCESSES: usize = 512;

pub struct Limits {
    pub below_normal: bool,
    pub memory_mb: usize,
}

pub struct Contained {
    job: Owned,
    process: Owned,
    pub pid: u32,
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Start `exe` with one argument (which holds no quote) in a new job.
pub fn start(exe: &Path, argument: &str, limits: &Limits) -> Result<Contained, String> {
    if argument.contains('"') {
        return Err(format!("an argument with a quote: {argument}"));
    }
    let job = new_job(limits)?;
    let application = wide(exe.as_os_str());
    let mut line = wide(OsStr::new(&format!("\"{}\" \"{argument}\"", exe.display())));
    let folder = wide(exe.parent().unwrap_or(Path::new(".")).as_os_str());
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut started = PROCESS_INFORMATION::default();
    // SAFETY: every string ends with a zero and outlives the call; no handle
    // is inherited. The process is suspended until it is in the job.
    unsafe {
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            PWSTR(line.as_mut_ptr()),
            None,
            None,
            false,
            CREATE_SUSPENDED | CREATE_NO_WINDOW,
            None,
            PCWSTR(folder.as_ptr()),
            &startup,
            &mut started,
        )
    }
    .map_err(|e| format!("starting {}: {e}", exe.display()))?;
    let contained = Contained {
        job,
        process: Owned(started.hProcess),
        pid: started.dwProcessId,
    };
    let thread = Owned(started.hThread);
    // SAFETY: all three handles are open. On an error the suspended process
    // is ended before the handles close.
    unsafe {
        if let Err(e) = AssignProcessToJobObject(contained.job.0, contained.process.0) {
            contained.kill()?;
            return Err(format!("putting the host into its job: {e}"));
        }
        if ResumeThread(thread.0) == u32::MAX {
            contained.kill()?;
            return Err(format!(
                "letting the host run: {}",
                windows::core::Error::from_win32()
            ));
        }
    }
    Ok(contained)
}

fn new_job(limits: &Limits) -> Result<Owned, String> {
    // SAFETY: no name and no security attributes; the handle is owned below.
    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
        .map(Owned)
        .map_err(|e| format!("making the host's job: {e}"))?;
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_JOB_MEMORY;
    info.JobMemoryLimit = limits.memory_mb * 1024 * 1024;
    if limits.below_normal {
        // Chromium raises and lowers its own children; the job's class wins.
        info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PRIORITY_CLASS;
        info.BasicLimitInformation.PriorityClass = BELOW_NORMAL_PRIORITY_CLASS.0;
    }
    // SAFETY: the struct matches the information class and its own size.
    unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast::<c_void>(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    }
    .map_err(|e| format!("setting the host's job: {e}"))?;
    Ok(job)
}

/// The kernel's process id list, with room for `MAX_PROCESSES`.
#[repr(C)]
struct IdList {
    assigned: u32,
    listed: u32,
    ids: [usize; MAX_PROCESSES],
}

impl Contained {
    /// Wait for the host's main process; its exit code when it has ended.
    pub fn wait(&self, time: Duration) -> Result<Option<u32>, String> {
        // SAFETY: the process handle is open.
        let waited = unsafe { WaitForSingleObject(self.process.0, time.as_millis() as u32) };
        if waited == WAIT_TIMEOUT {
            return Ok(None);
        }
        if waited != WAIT_OBJECT_0 {
            return Err(format!(
                "waiting for the host: {}",
                windows::core::Error::from_win32()
            ));
        }
        let mut code = 0;
        // SAFETY: the process handle is open and `code` is writable.
        unsafe { GetExitCodeProcess(self.process.0, &mut code) }
            .map_err(|e| format!("the host's exit code: {e}"))?;
        Ok(Some(code))
    }

    /// End the host's main process only.
    pub fn kill(&self) -> Result<(), String> {
        // SAFETY: the process handle is open.
        unsafe { TerminateProcess(self.process.0, 1) }.map_err(|e| format!("ending the host: {e}"))
    }

    /// End every process of the job.
    pub fn kill_all(&self) -> Result<(), String> {
        // SAFETY: the job handle is open.
        unsafe { TerminateJobObject(self.job.0, 1) }.map_err(|e| format!("ending the job: {e}"))
    }

    fn query<T>(
        &self,
        class: windows::Win32::System::JobObjects::JOBOBJECTINFOCLASS,
        out: &mut T,
    ) -> Result<(), String> {
        // SAFETY: `out` is the struct of `class`, passed with its own size.
        unsafe {
            QueryInformationJobObject(
                self.job.0,
                class,
                (&raw mut *out).cast::<c_void>(),
                size_of::<T>() as u32,
                None,
            )
        }
        .map_err(|e| format!("asking the job: {e}"))
    }

    /// The ids of the processes that run in the job.
    pub fn processes(&self) -> Result<Vec<u32>, String> {
        let mut list = Box::new(IdList {
            assigned: 0,
            listed: 0,
            ids: [0; MAX_PROCESSES],
        });
        self.query(JobObjectBasicProcessIdList, list.as_mut())?;
        let ids = list.ids.iter().take(list.listed as usize);
        Ok(ids.map(|&id| id as u32).collect())
    }

    /// Processor seconds of the whole tree, ended processes included.
    pub fn processor_seconds(&self) -> Result<f64, String> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        self.query(JobObjectBasicAccountingInformation, &mut info)?;
        Ok((info.TotalUserTime + info.TotalKernelTime) as f64 / 1e7)
    }

    /// The most memory the whole tree had committed at once.
    pub fn peak_memory_mb(&self) -> Result<f64, String> {
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        self.query(JobObjectExtendedLimitInformation, &mut info)?;
        Ok(info.PeakJobMemoryUsed as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::processes;

    const LIMITS: Limits = Limits {
        below_normal: true,
        memory_mb: 512,
    };

    fn cmd() -> std::path::PathBuf {
        std::path::PathBuf::from(std::env::var_os("ComSpec").unwrap())
    }

    #[test]
    fn a_job_holds_the_children_too_and_ends_them() {
        // cmd starts ping: two processes, both below normal.
        let c = start(&cmd(), "/c ping -n 60 127.0.0.1 >nul", &LIMITS).unwrap();
        let mut pids = Vec::new();
        for _ in 0..100 {
            pids = c.processes().unwrap();
            if pids.len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(pids.len() >= 2 && pids.contains(&c.pid), "{pids:?}");
        for pid in &pids {
            assert_eq!(processes::describe(*pid).unwrap().priority, "below normal");
        }
        assert!(c.peak_memory_mb().unwrap() > 0.0);
        drop(c);
        for _ in 0..100 {
            if pids.iter().all(|p| processes::describe(*p).is_err()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the job left processes behind: {pids:?}");
    }

    #[test]
    fn an_exit_code_comes_through_and_the_job_empties() {
        let c = start(&cmd(), "/c exit 7", &LIMITS).unwrap();
        assert_eq!(c.wait(Duration::from_secs(20)).unwrap(), Some(7));
        // The console's own process (conhost) ends a moment after its program.
        for _ in 0..100 {
            if c.processes().unwrap().is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("still in the job: {:?}", c.processes());
    }

    #[test]
    fn a_contained_process_is_no_admin() {
        // Also where this test itself is one, as on a hosted runner.
        let c = start(&cmd(), "/c ping -n 60 127.0.0.1 >nul", &LIMITS).unwrap();
        let p = processes::describe(c.pid).unwrap();
        assert!(!p.elevated && p.integrity == "medium", "{p:?}");
    }

    #[test]
    fn a_quote_cannot_end_the_argument() {
        assert!(start(&cmd(), "a\" b", &LIMITS).is_err());
    }
}
