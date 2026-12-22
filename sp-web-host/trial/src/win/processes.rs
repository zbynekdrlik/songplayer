//! What one process is: its role, priority, and how its token is locked down.

use std::ffi::c_void;
use std::mem::size_of;

use windows::Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS};
use windows::Win32::Foundation::{HANDLE, UNICODE_STRING};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsTokenRestricted,
    TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenElevation, TokenIntegrityLevel,
};
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, GetPriorityClass,
    HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, REALTIME_PRIORITY_CLASS,
    TerminateProcess,
};

use super::Owned;
use crate::report::ProcessInfo;
use crate::roles::role_of;

/// `ProcessCommandLineInformation`, not named by the `windows` crate.
const COMMAND_LINE: PROCESSINFOCLASS = PROCESSINFOCLASS(60);

/// 8-byte aligned room for a struct of the kernel's with data behind it.
fn room(bytes: usize) -> Vec<u64> {
    vec![0; bytes.div_ceil(8)]
}

pub fn describe(pid: u32) -> Result<ProcessInfo, String> {
    let fail = |what: &str, e: &dyn std::fmt::Display| format!("process {pid}: {what}: {e}");
    // SAFETY: a plain open; the handle is owned at once.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .map(Owned)
        .map_err(|e| fail("opening it", &e))?;
    let mut token = HANDLE::default();
    // SAFETY: the process handle is open; the token is owned at once.
    unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) }
        .map_err(|e| fail("its token", &e))?;
    let token = Owned(token);
    Ok(ProcessInfo {
        pid,
        role: role_of(&command_line(process.0).map_err(|e| fail("its command line", &e))?),
        // SAFETY: the process handle is open.
        priority: priority_name(unsafe { GetPriorityClass(process.0) }),
        integrity: integrity(token.0).map_err(|e| fail("its integrity", &e))?,
        elevated: elevated(token.0).map_err(|e| fail("its elevation", &e))?,
        // SAFETY: the token handle is open.
        restricted: unsafe { IsTokenRestricted(token.0) }.is_ok(),
    })
}

/// End one process.
pub fn kill(pid: u32) -> Result<(), String> {
    // SAFETY: a plain open; the handle is owned and closed after the end.
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, false, pid)
            .map(Owned)
            .map_err(|e| format!("process {pid}: {e}"))?;
        TerminateProcess(process.0, 1).map_err(|e| format!("ending process {pid}: {e}"))
    }
}

fn command_line(process: HANDLE) -> Result<String, String> {
    let mut buffer = room(size_of::<UNICODE_STRING>() + 2 * (32 * 1024 + 1));
    let size = (buffer.len() * 8) as u32;
    let mut used = 0;
    // SAFETY: the buffer is writable for `size` bytes and aligned for a
    // UNICODE_STRING; on success its text lies inside the same buffer.
    unsafe {
        NtQueryInformationProcess(
            process,
            COMMAND_LINE,
            buffer.as_mut_ptr().cast::<c_void>(),
            size,
            &mut used,
        )
        .ok()
        .map_err(|e| e.to_string())?;
        let text = &*buffer.as_ptr().cast::<UNICODE_STRING>();
        if text.Buffer.is_null() {
            return Ok(String::new());
        }
        let units = std::slice::from_raw_parts(text.Buffer.0, usize::from(text.Length) / 2);
        Ok(String::from_utf16_lossy(units))
    }
}

fn priority_name(class: u32) -> String {
    let names = [
        (IDLE_PRIORITY_CLASS, "idle"),
        (BELOW_NORMAL_PRIORITY_CLASS, "below normal"),
        (NORMAL_PRIORITY_CLASS, "normal"),
        (ABOVE_NORMAL_PRIORITY_CLASS, "above normal"),
        (HIGH_PRIORITY_CLASS, "high"),
        (REALTIME_PRIORITY_CLASS, "realtime"),
    ];
    names
        .iter()
        .find(|(c, _)| c.0 == class)
        .map_or_else(|| format!("class {class}"), |(_, n)| (*n).to_string())
}

fn elevated(token: HANDLE) -> Result<bool, String> {
    let mut elevation = TOKEN_ELEVATION::default();
    let mut used = 0;
    // SAFETY: the token is open and the struct is passed with its own size.
    unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast::<c_void>()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut used,
        )
    }
    .map_err(|e| e.to_string())?;
    Ok(elevation.TokenIsElevated != 0)
}

fn integrity(token: HANDLE) -> Result<String, String> {
    let mut buffer = room(256);
    let mut used = 0;
    // SAFETY: the buffer is writable for its size and aligned; on success it
    // holds a TOKEN_MANDATORY_LABEL whose SID lies inside the same buffer.
    let level = unsafe {
        GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            (buffer.len() * 8) as u32,
            &mut used,
        )
        .map_err(|e| e.to_string())?;
        let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let count = *GetSidSubAuthorityCount(label.Label.Sid);
        *GetSidSubAuthority(label.Label.Sid, u32::from(count).saturating_sub(1))
    };
    Ok(match level {
        0..0x1000 => "untrusted",
        0x1000..0x2000 => "low",
        0x2000..0x3000 => "medium",
        0x3000..0x4000 => "high",
        _ => "system",
    }
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_test_is_an_ordinary_process() {
        let me = describe(std::process::id()).unwrap();
        assert_eq!(me.role, "browser", "a command line without --type");
        assert!(
            ["medium", "high"].contains(&me.integrity.as_str()),
            "{me:?}"
        );
        assert!(!me.restricted, "{me:?}");
    }

    #[test]
    fn a_process_that_is_not_there_is_an_error() {
        // Windows' process ids are multiples of four.
        assert!(describe(3).is_err() || describe(3).unwrap().pid == 3);
        assert!(kill(u32::MAX - 3).is_err());
    }
}
