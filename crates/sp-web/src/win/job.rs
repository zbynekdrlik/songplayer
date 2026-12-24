//! A process that runs inside a Job object from its first instruction: it and
//! everything it starts keep below-normal priority, share one memory and one
//! processor limit, and end when the job is closed, however the starter ended. It never has admin
//! rights ([`super::token`]), and what it prints goes to a file.

use std::ffi::{OsStr, c_void};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;

use windows::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
    JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PRIORITY_CLASS,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOBOBJECTINFOCLASS, JobObjectBasicAccountingInformation,
    JobObjectBasicProcessIdList, JobObjectCpuRateControlInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessAsUserW,
    CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    GetExitCodeProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, STARTUPINFOW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use super::token::Plain;
use super::{Owned, room};

/// The most processes one look lists.
const MAX_PROCESSES: usize = 512;

pub struct Limits {
    pub below_normal: bool,
    pub memory_mb: usize,
    /// The most of the whole PC's processor time, 1 to 100.
    pub processor_percent: Option<u8>,
}

/// Who is in a job; it does not keep the job alive.
pub struct Members(Weak<Owned>);

impl Members {
    /// Whether process `pid` is in the job; nobody is once the job is gone.
    pub fn has(&self, pid: u32) -> Result<bool, String> {
        match self.0.upgrade() {
            Some(job) => Ok(processes_of(&job)?.contains(&pid)),
            None => Ok(false),
        }
    }
}

pub struct Contained {
    job: Arc<Owned>,
    process: Owned,
    pub pid: u32,
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// The list of the handles a new process inherits: only its output file, not
/// whatever else the starter has open.
struct Inherited {
    list: Vec<u64>,
    /// The list points here.
    _handle: Box<HANDLE>,
}

impl Inherited {
    fn new(handle: HANDLE) -> windows::core::Result<Self> {
        let handle = Box::new(handle);
        let none = LPPROC_THREAD_ATTRIBUTE_LIST::default();
        let mut size = 0;
        // SAFETY: the first call only asks for the size and always "fails"; the
        // second one gets that much room, and the handle's box outlives the list.
        unsafe {
            if let Err(e) = InitializeProcThreadAttributeList(none, 1, 0, &mut size)
                && size == 0
            {
                return Err(e);
            }
            let mut made = Self {
                list: room(size),
                _handle: handle,
            };
            InitializeProcThreadAttributeList(made.pointer(), 1, 0, &mut size)?;
            UpdateProcThreadAttribute(
                made.pointer(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some((&raw const *made._handle).cast()),
                size_of::<HANDLE>(),
                None,
                None,
            )?;
            Ok(made)
        }
    }

    fn pointer(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.list.as_mut_ptr().cast())
    }
}

impl Drop for Inherited {
    fn drop(&mut self) {
        // SAFETY: `new` gives out only initialised lists.
        unsafe { DeleteProcThreadAttributeList(self.pointer()) };
    }
}

/// Start `exe` with one argument (which holds no quote) in a new job, with
/// `plain` as its token, and its stdout and stderr in the new file `output`.
pub fn start(
    exe: &Path,
    argument: &str,
    limits: &Limits,
    plain: Option<&Plain>,
    output: &Path,
) -> Result<Contained, String> {
    if argument.contains('"') {
        return Err(format!("an argument with a quote: {argument}"));
    }
    let job = new_job(limits)?;
    let application = wide(exe.as_os_str());
    let mut line = wide(OsStr::new(&format!("\"{}\" \"{argument}\"", exe.display())));
    let folder = wide(exe.parent().unwrap_or(Path::new(".")).as_os_str());
    let file =
        std::fs::File::create(output).map_err(|e| format!("making {}: {e}", output.display()))?;
    let out = HANDLE(file.as_raw_handle());
    // SAFETY: the file is open until the end of this function.
    unsafe { SetHandleInformation(out, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
        .map_err(|e| format!("the host's output: {e}"))?;
    let mut inherited = Inherited::new(out).map_err(|e| format!("the host's output: {e}"))?;
    let startup = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdOutput: out,
            hStdError: out,
            ..Default::default()
        },
        lpAttributeList: inherited.pointer(),
    };
    let mut started = PROCESS_INFORMATION::default();
    let flags = CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT;
    // SAFETY: every string ends with a zero and outlives the call, and so do the
    // handle list and the token. No token means the starter's own. The process
    // is suspended until it is in the job.
    unsafe {
        let application = PCWSTR(application.as_ptr());
        let line = PWSTR(line.as_mut_ptr());
        let folder = PCWSTR(folder.as_ptr());
        let startup = &startup.StartupInfo;
        match plain {
            Some(plain) => CreateProcessAsUserW(
                plain.token.0,
                application,
                line,
                None,
                None,
                true,
                flags,
                None,
                folder,
                startup,
                &mut started,
            ),
            None => CreateProcessW(
                application,
                line,
                None,
                None,
                true,
                flags,
                None,
                folder,
                startup,
                &mut started,
            ),
        }
    }
    .map_err(|e| format!("starting {}: {e}", exe.display()))?;
    let contained = Contained {
        job: Arc::new(job),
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
    if let Some(percent) = limits.processor_percent {
        let mut rate = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
            ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
            ..Default::default()
        };
        // In hundredths of a percent.
        rate.Anonymous.CpuRate = u32::from(percent) * 100;
        // SAFETY: the struct matches the information class and its own size.
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectCpuRateControlInformation,
                (&raw const rate).cast::<c_void>(),
                size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
            )
        }
        .map_err(|e| format!("limiting the host's processor time: {e}"))?;
    }
    Ok(job)
}

/// The kernel's process id list, with room for `MAX_PROCESSES`.
#[repr(C)]
struct IdList {
    assigned: u32,
    listed: u32,
    ids: [usize; MAX_PROCESSES],
}

fn query<T>(job: &Owned, class: JOBOBJECTINFOCLASS, out: &mut T) -> Result<(), String> {
    // SAFETY: `out` is the struct of `class`, passed with its own size.
    unsafe {
        QueryInformationJobObject(
            job.0,
            class,
            (&raw mut *out).cast::<c_void>(),
            size_of::<T>() as u32,
            None,
        )
    }
    .map_err(|e| format!("asking the job: {e}"))
}

fn processes_of(job: &Owned) -> Result<Vec<u32>, String> {
    let mut list = Box::new(IdList {
        assigned: 0,
        listed: 0,
        ids: [0; MAX_PROCESSES],
    });
    query(job, JobObjectBasicProcessIdList, list.as_mut())?;
    let ids = list.ids.iter().take(list.listed as usize);
    Ok(ids.map(|&id| id as u32).collect())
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

    /// Open for this process what the host names by its own handle.
    pub fn open_handle(&self, theirs: u64) -> Result<OwnedHandle, String> {
        let mut ours = HANDLE::default();
        // SAFETY: the process handle is open, with all rights over its child;
        // a number that is no handle there is an error. The copy is owned at
        // once.
        unsafe {
            DuplicateHandle(
                self.process.0,
                HANDLE(theirs as *mut c_void),
                GetCurrentProcess(),
                &mut ours,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
            .map_err(|e| format!("a handle of the host: {e}"))?;
            Ok(OwnedHandle::from_raw_handle(ours.0))
        }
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

    /// The ids of the processes that run in the job.
    pub fn processes(&self) -> Result<Vec<u32>, String> {
        processes_of(&self.job)
    }

    pub fn members(&self) -> Members {
        Members(Arc::downgrade(&self.job))
    }

    /// Processor seconds of the whole tree, ended processes included.
    pub fn processor_seconds(&self) -> Result<f64, String> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        query(&self.job, JobObjectBasicAccountingInformation, &mut info)?;
        Ok((info.TotalUserTime + info.TotalKernelTime) as f64 / 1e7)
    }

    /// The most memory the whole tree had committed at once.
    pub fn peak_memory_mb(&self) -> Result<f64, String> {
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        query(&self.job, JobObjectExtendedLimitInformation, &mut info)?;
        Ok(info.PeakJobMemoryUsed as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::{processes, token};

    const LIMITS: Limits = Limits {
        below_normal: true,
        memory_mb: 512,
        processor_percent: None,
    };

    fn cmd() -> std::path::PathBuf {
        std::path::PathBuf::from(std::env::var_os("ComSpec").unwrap())
    }

    /// A started `cmd` and the folder with its output.
    fn run(argument: &str) -> Result<(Contained, tempfile::TempDir), String> {
        let dir = tempfile::tempdir().unwrap();
        let plain = token::plain()?;
        let out = dir.path().join("out.txt");
        let c = start(&cmd(), argument, &LIMITS, plain.as_ref(), &out)?;
        Ok((c, dir))
    }

    #[test]
    fn what_it_prints_is_kept() {
        let (c, dir) = run("/c echo the reason 1>&2").unwrap();
        assert_eq!(c.wait(Duration::from_secs(20)).unwrap(), Some(0));
        let said = std::fs::read_to_string(dir.path().join("out.txt")).unwrap();
        // cmd also prints the quote that ends its one argument.
        assert_eq!(said.trim_end_matches([' ', '"', '\r', '\n']), "the reason");
    }

    #[test]
    fn a_job_holds_the_children_too_and_ends_them() {
        // cmd starts ping: two processes, both below normal.
        let (c, _dir) = run("/c ping -n 60 127.0.0.1 >nul").unwrap();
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
        let members = c.members();
        assert_eq!(members.has(c.pid), Ok(true));
        assert_eq!(members.has(std::process::id()), Ok(false));
        let pid = c.pid;
        drop(c);
        assert_eq!(members.has(pid), Ok(false), "it holds no job open");
        for _ in 0..100 {
            if pids.iter().all(|p| processes::describe(*p).is_err()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the job left processes behind: {pids:?}");
    }

    #[test]
    fn a_wild_process_gets_its_share_and_no_more() {
        let dir = tempfile::tempdir().unwrap();
        let used = |percent| {
            let limits = Limits {
                processor_percent: percent,
                ..LIMITS
            };
            let out = dir.path().join(format!("{percent:?}.txt"));
            let wild = "/c for /l %i in (0,0,1) do @rem";
            let c = start(&cmd(), wild, &limits, None, &out).unwrap();
            std::thread::sleep(Duration::from_secs(3));
            c.processor_seconds().unwrap()
        };
        let cores = std::thread::available_parallelism().unwrap().get() as f64;
        // One thread's whole core, and 2 % of the PC.
        let (free, limited) = (used(None), used(Some(2)));
        assert!(free > 1.5, "{free} s");
        assert!(
            limited < 3.0 * cores * 0.02 * 2.0,
            "{limited} s of {free} s"
        );
        assert!(limited > 0.0);
    }

    #[test]
    fn an_exit_code_comes_through_and_the_job_empties() {
        let (c, _dir) = run("/c exit 7").unwrap();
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
        let (c, _dir) = run("/c ping -n 60 127.0.0.1 >nul").unwrap();
        let p = processes::describe(c.pid).unwrap();
        assert!(!p.elevated && p.integrity == "medium", "{p:?}");
    }

    #[test]
    fn a_handle_that_is_not_there_is_not_opened() {
        let (c, _dir) = run("/c ping -n 60 127.0.0.1 >nul").unwrap();
        assert!(c.open_handle(0x7fff_fff4).is_err());
        assert!(c.open_handle(0).is_err());
    }

    #[test]
    fn a_quote_cannot_end_the_argument() {
        assert!(run("a\" b").is_err());
    }
}
