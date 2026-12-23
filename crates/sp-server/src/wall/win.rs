//! #259: the wall's raw reads on Windows (`wall`'s glue):
//!
//! - NVAPI through the helper process (#414, `nvapi_helper.rs`), only when
//!   the decision needs it (`read.rs`): its DLL is never loaded in here;
//! - Windows' displays (`EnumDisplayDevicesW` + `EnumDisplaySettingsW`),
//!   each with its device key (the id Arena saves for it); a display whose
//!   settings cannot be read is left out (it detached meanwhile), never the
//!   whole list failed;
//! - Arena's saved setup files in `%USERPROFILE%\Documents`
//!   (`resolume.rs`, bounded reads);
//! - the processes (a Toolhelp snapshot: their image file names and parent
//!   ids, no handle to any process opened);
//! - Arena's top-level windows (`EnumWindows`);
//! - #254, for the guard: an Arena process's start and CPU time
//!   (`GetProcessTimes` on a handle opened for limited query only) and
//!   whether a visible window of it does not answer an empty message
//!   (`WM_NULL`) within [`ANSWER_MS`] (#414: `IsHungAppWindow`, read
//!   before, said nothing of a suspended Arena).
//!
//! Nothing here spawns a process and nothing on the box is changed (the guard's
//! one act is `guard_win.rs`'s, never this file's). Every
//! decision on what was read is `read.rs`'s and `decide.rs`'s, tested on
//! Linux; this file only reads. Not compiled on the Linux runner, so every
//! fn is `mutants::skip`.
//!
//! Coordinates: the display and window reads run with the reading thread
//! per-monitor DPI aware (v2, `SetThreadDpiAwarenessContext`, the thread's
//! previous context restored after: the read runs on a pooled blocking
//! thread), so `GetWindowRect` and each display's `dmPosition` /
//! `dmPelsWidth` / `dmPelsHeight` are physical pixels on one virtual
//! desktop, and Arena's window and the span are compared as read, whatever
//! the process's own awareness or a display's scaling.

use std::path::{Path, PathBuf};

use sp_core::wall::{ArenaWindow, Display};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};

use super::guard::ProcessTimes;
use super::read::{NvidiaFacts, ProcessEntry, WallReader};
use super::resolume;

/// The most display devices enumerated.
const MAX_DEVICES: u32 = 64;

/// The most processes listed.
const MAX_PROCESSES: usize = 16_384;

/// The longest window title read, in UTF-16 units.
const TITLE_UNITS: usize = 512;

/// How long a window has to answer an empty message, milliseconds. The guard
/// acts only after 30 s of no answer with no CPU time spent (`guard.rs`).
const ANSWER_MS: u32 = 1_000;

/// `units` up to its first NUL, as a string.
#[cfg_attr(test, mutants::skip)] // Windows glue
fn wide_string(units: &[u16]) -> String {
    let len = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..len])
}

/// `EnumWindows`' callback: every top-level window into the list `lparam`
/// points to.
#[cfg_attr(test, mutants::skip)] // Windows glue
unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut Vec<HWND>` `windows_of` passed; it lives
    // for the whole `EnumWindows` call, which calls this on its own thread.
    let windows = unsafe { &mut *(lparam as *mut Vec<HWND>) };
    windows.push(hwnd);
    1
}

/// The reading thread per-monitor DPI aware (v2) while this lives, its
/// previous awareness restored after (the read runs on a pooled thread).
struct DpiAware(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT);

impl DpiAware {
    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn per_monitor() -> Self {
        use windows_sys::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };
        // SAFETY: sets this thread's awareness to a predefined context and
        // answers the previous one (null when refused: nothing changed).
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for DpiAware {
    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: restores the context this thread had before.
            unsafe { windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

/// Every top-level window (`EnumWindows`).
#[cfg_attr(test, mutants::skip)] // Windows glue
fn top_level_windows() -> Result<Vec<HWND>, String> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows;
    let mut handles: Vec<HWND> = Vec::new();
    // SAFETY: `collect_window` only pushes onto `handles`, which outlives
    // the call.
    let listed = unsafe {
        EnumWindows(
            Some(collect_window),
            &mut handles as *mut Vec<HWND> as LPARAM,
        )
    };
    if listed == 0 {
        // SAFETY: reads this thread's last error.
        let error = unsafe { GetLastError() };
        return Err(format!("EnumWindows failed (error {error})"));
    }
    Ok(handles)
}

/// #254: a FILETIME's halves (`(low, high)`).
#[cfg_attr(test, mutants::skip)] // Windows glue
fn halves(time: &windows_sys::Win32::Foundation::FILETIME) -> (u32, u32) {
    (time.dwLowDateTime, time.dwHighDateTime)
}

/// #254: the start and CPU time of the process `handle` was opened for
/// (with at least `PROCESS_QUERY_LIMITED_INFORMATION`); `pid` names it in
/// the error. Shared with the guard's end (`guard_win.rs`), which checks
/// Arena's start time before it ends it.
#[cfg_attr(test, mutants::skip)] // Windows glue
pub(super) fn process_times(
    handle: windows_sys::Win32::Foundation::HANDLE,
    pid: u32,
) -> Result<ProcessTimes, String> {
    use windows_sys::Win32::Foundation::{FILETIME, GetLastError};
    use windows_sys::Win32::System::Threading::GetProcessTimes;
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: `handle` is an open process handle; the four FILETIMEs
    // outlive the call.
    let read =
        unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) };
    if read == 0 {
        // SAFETY: reads this thread's last error.
        let error = unsafe { GetLastError() };
        return Err(format!("GetProcessTimes({pid}) failed (error {error})"));
    }
    Ok(ProcessTimes::from_filetimes(
        halves(&created),
        halves(&kernel),
        halves(&user),
    ))
}

/// The box's reads on Windows.
pub struct WinReader;

impl WallReader for WinReader {
    /// #414: asked of the helper process, which alone loads NVAPI.
    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn nvidia(&self) -> NvidiaFacts {
        super::nvapi_helper::ask()
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn documents(&self) -> Result<PathBuf, String> {
        resolume::documents(std::env::var_os("USERPROFILE"))
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn file(&self, path: &Path) -> Result<Option<String>, String> {
        resolume::read_bounded(path)
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn displays(&self) -> Result<Vec<Display>, String> {
        use windows_sys::Win32::Graphics::Gdi::{
            DEVMODEW, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_PRIMARY_DEVICE,
            DISPLAY_DEVICEW, ENUM_CURRENT_SETTINGS, EnumDisplayDevicesW, EnumDisplaySettingsW,
        };
        let _dpi = DpiAware::per_monitor();
        let mut displays = Vec::new();
        for index in 0..MAX_DEVICES {
            // SAFETY: DISPLAY_DEVICEW is plain data; all zeroes is a value.
            let mut device: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
            device.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            // SAFETY: `device` is a DISPLAY_DEVICEW whose `cb` is its size;
            // a null device name lists the adapters' outputs.
            if unsafe { EnumDisplayDevicesW(std::ptr::null(), index, &mut device, 0) } == 0 {
                break;
            }
            if device.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP == 0 {
                continue;
            }
            let name = wide_string(&device.DeviceName);
            // SAFETY: DEVMODEW is plain data; all zeroes is a value.
            let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
            mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            // SAFETY: `DeviceName` is NUL-terminated (the call above wrote
            // it) and `mode` a DEVMODEW whose `dmSize` is its size.
            let read = unsafe {
                EnumDisplaySettingsW(device.DeviceName.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode)
            };
            if read == 0 {
                // Detached since it was listed: left out, the rest kept.
                tracing::debug!(display = %name, "wall: EnumDisplaySettingsW failed, display left out");
                continue;
            }
            // SAFETY: for a display device the union holds the display's
            // fields (its position).
            let position = unsafe { mode.Anonymous1.Anonymous2.dmPosition };
            displays.push(Display {
                name,
                // The display's registry key, the one Arena saves as its
                // `deviceId` (`\Registry\Machine\…\Video\{GUID}\000N`).
                device_key: wide_string(&device.DeviceKey),
                primary: device.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0,
                x: position.x,
                y: position.y,
                width: mode.dmPelsWidth,
                height: mode.dmPelsHeight,
                hz: mode.dmDisplayFrequency,
            });
        }
        Ok(displays)
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn processes(&self) -> Result<Vec<ProcessEntry>, String> {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        };
        // SAFETY: a snapshot of the process list; closed below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            // SAFETY: reads this thread's last error.
            let error = unsafe { GetLastError() };
            return Err(format!("CreateToolhelp32Snapshot failed (error {error})"));
        }
        let mut processes = Vec::new();
        // SAFETY: PROCESSENTRY32W is plain data; all zeroes is a value.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: `snapshot` is open and `entry` a PROCESSENTRY32W whose
        // `dwSize` is its size (each call below likewise).
        let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
        while more && processes.len() < MAX_PROCESSES {
            processes.push(ProcessEntry {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                image: wide_string(&entry.szExeFile),
            });
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
        }
        // SAFETY: the snapshot is closed once, here.
        unsafe { CloseHandle(snapshot) };
        Ok(processes)
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn windows_of(&self, pids: &[u32]) -> Result<Vec<ArenaWindow>, String> {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
        };
        let _dpi = DpiAware::per_monitor();
        let handles = top_level_windows()?;
        let mut windows = Vec::new();
        for hwnd in handles {
            let mut pid = 0_u32;
            // SAFETY: `hwnd` came from EnumWindows (a window closed since
            // answers 0); `pid` outlives the call.
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if !pids.contains(&pid) {
                continue;
            }
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: as above; `rect` outlives the call.
            if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
                continue; // the window closed meanwhile
            }
            let mut title = [0_u16; TITLE_UNITS];
            // SAFETY: `title` holds TITLE_UNITS units; the call writes at
            // most that many, its NUL included, and answers the length. For
            // another process's window it reads the caption and sends no
            // message to that (perhaps hung) process.
            let len = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), TITLE_UNITS as i32) };
            let len = usize::try_from(len).unwrap_or(0).min(TITLE_UNITS);
            windows.push(ArenaWindow {
                title: String::from_utf16_lossy(&title[..len]),
                // SAFETY: as above.
                visible: unsafe { IsWindowVisible(hwnd) } != 0,
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
            });
        }
        Ok(windows)
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn times(&self, pid: u32) -> Result<ProcessTimes, String> {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: opens the process for a limited query only (no right to
        // change it); closed below.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            // SAFETY: reads this thread's last error.
            let error = unsafe { GetLastError() };
            return Err(format!("OpenProcess({pid}) failed (error {error})"));
        }
        let times = process_times(handle, pid);
        // SAFETY: the handle is closed once, here.
        unsafe { CloseHandle(handle) };
        times
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn hung(&self, pid: u32) -> Result<bool, String> {
        use windows_sys::Win32::Foundation::{ERROR_TIMEOUT, GetLastError, SetLastError};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowThreadProcessId, IsWindowVisible, SMTO_BLOCK, SMTO_ERRORONEXIT,
            SendMessageTimeoutW, WM_NULL,
        };
        for hwnd in top_level_windows()? {
            let mut owner = 0_u32;
            // SAFETY: `hwnd` came from EnumWindows (a window closed since
            // answers 0); `owner` outlives the call.
            unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
            // SAFETY: as above.
            if owner != pid || unsafe { IsWindowVisible(hwnd) } == 0 {
                continue;
            }
            // SAFETY: as above. WM_NULL does nothing in its window; the last
            // error is cleared first, so a failure with none reads 0. Never
            // SMTO_ABORTIFHUNG: once Windows itself calls the window hung (5 s)
            // it gives up at once WITHOUT ERROR_TIMEOUT, and reads as answered
            // here (CI run 51296406860, `win_tests.rs`).
            let (answered, error) = unsafe {
                SetLastError(0);
                let answered = SendMessageTimeoutW(
                    hwnd,
                    WM_NULL,
                    0,
                    0,
                    SMTO_BLOCK | SMTO_ERRORONEXIT,
                    ANSWER_MS,
                    std::ptr::null_mut(),
                );
                (answered, GetLastError())
            };
            // Any other failure is a window closed meanwhile.
            if answered == 0 && error == ERROR_TIMEOUT {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
#[path = "win_tests.rs"]
mod tests;
