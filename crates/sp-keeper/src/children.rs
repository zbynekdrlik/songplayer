//! #418: what the app starts ends with it, however the app ends. A yt-dlp
//! that outlived its app held the ports of the app's Dante output for an hour,
//! and no app after it had sound.
//!
//! The app puts ITSELF into a Windows job that ends all its processes when
//! its last handle closes. The app holds the only one, so its end closes it.
//! Every child is in the job from its first instruction, and so are the
//! child's own children. The jobs that single children get later (CPU and
//! memory limits, the ASIO and the web page host) nest inside this one.
//!
//! The keeper must outlive the app: it is started BEFORE [`hold`]. So no child
//! needs a way out of the job, and there is none.

use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle};

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// Puts this process and everything it starts from now on under one end.
pub fn hold() -> Result<(), String> {
    let failed = |what: &str| format!("{what}: {}", std::io::Error::last_os_error());
    // SAFETY: no name and no attributes (so no child inherits the handle); a
    // job that was made is owned at once.
    let job = unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(failed("making the app's job"));
        }
        OwnedHandle::from_raw_handle(job)
    };
    // SAFETY: a plain C struct of numbers.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the job is open; the struct is the class's own, with its size.
    let set = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
    };
    if set == 0 {
        return Err(failed("setting the app's job"));
    }
    // SAFETY: the job is open; the other one is this process's pseudo handle.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), GetCurrentProcess()) } == 0 {
        return Err(failed("putting the app into its job"));
    }
    // Never closed by us: that would end this process. Windows closes it at
    // the process's end.
    let _ = job.into_raw_handle();
    Ok(())
}

#[cfg(test)]
#[path = "children_tests.rs"]
mod tests;
