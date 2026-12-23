//! #259: the wall's raw reads on Windows (`wall`'s glue):
//!
//! - NVAPI from `%SystemRoot%\System32\nvapi64.dll`, loaded by that full
//!   path at run time with `libloading` (as sp-ndi loads NDI: no NVIDIA SDK
//!   at build time), every entry point reached through its one export
//!   `nvapi_QueryInterface`; a box without that file reads "no NVIDIA". It
//!   is read only when the decision needs it (`read.rs`), loaded once and
//!   kept, initialised again after a read that answered a non-OK status, a
//!   failed load or initialise answered from memory for 60 s
//!   (`nvapi::Session`); its connected displays and its grids are two
//!   reads, one failing never discards the other;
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
//! Nothing spawns a process and nothing on the box is changed (the guard's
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

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use sp_core::wall::{ArenaWindow, Display};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};

use super::guard::ProcessTimes;
use super::nvapi::{self, NvGpuDisplayIds, NvMosaicGridTopoV2, Session};
use super::read::{NvidiaRaw, ProcessEntry, WallReader};
use super::resolume;

type QueryInterface = unsafe extern "C" fn(u32) -> *mut c_void;
type Initialize = unsafe extern "C" fn() -> i32;
type EnumPhysicalGpus = unsafe extern "C" fn(*mut *mut c_void, *mut u32) -> i32;
type GetConnectedDisplayIds =
    unsafe extern "C" fn(*mut c_void, *mut NvGpuDisplayIds, *mut u32, u32) -> i32;
type EnumDisplayGrids = unsafe extern "C" fn(*mut NvMosaicGridTopoV2, *mut u32) -> i32;

/// The most displays one GPU's list, or the grid list, is read for.
const MAX_LISTED: usize = 64;

/// The most display devices enumerated.
const MAX_DEVICES: u32 = 64;

/// The most processes listed.
const MAX_PROCESSES: usize = 16_384;

/// The longest window title read, in UTF-16 units.
const TITLE_UNITS: usize = 512;

/// How long a window has to answer an empty message, milliseconds. The guard
/// acts only after 30 s of no answer with no CPU time spent (`guard.rs`).
const ANSWER_MS: u32 = 1_000;

/// The NVAPI entry points the check calls, from one loaded `nvapi64.dll`.
struct Nvapi {
    /// Keeps the DLL, and so every entry point below, loaded.
    #[allow(dead_code)] // held for its Drop only
    library: libloading::Library,
    initialize: Initialize,
    enum_gpus: EnumPhysicalGpus,
    connected_ids: GetConnectedDisplayIds,
    enum_grids: EnumDisplayGrids,
}

/// The process's NVAPI session (`nvapi::Session`: loaded once, initialised
/// again after a failed read, a failed set-up remembered for 60 s).
static NVAPI: Mutex<Session<Nvapi>> = Mutex::new(Session::unloaded());

/// Loads the driver's `nvapi64.dll` from `path` (its full System32 path,
/// never a bare name a search order could resolve elsewhere) and resolves
/// the entry points.
#[cfg_attr(test, mutants::skip)] // Windows glue
fn load(path: &Path) -> Result<Nvapi, String> {
    // SAFETY: the file is the NVIDIA driver's own library in System32;
    // loading it runs only its initialisation.
    let library = unsafe { libloading::Library::new(path) }
        .map_err(|e| format!("{} could not be loaded: {e}", path.display()))?;
    // SAFETY: `nvapi_QueryInterface` is NVAPI's one export, `unsigned int`
    // in, the entry point (or null) out.
    let query: QueryInterface = unsafe {
        *library
            .get::<QueryInterface>(b"nvapi_QueryInterface\0")
            .map_err(|e| format!("nvapi64.dll has no nvapi_QueryInterface: {e}"))?
    };
    let entry = |id: u32, name: &str| -> Result<*mut c_void, String> {
        // SAFETY: `query` takes any id and answers null for one it lacks.
        let pointer = unsafe { query(id) };
        if pointer.is_null() {
            Err(format!("nvapi64.dll has no {name}"))
        } else {
            Ok(pointer)
        }
    };
    // SAFETY (each transmute): NVAPI answers an id with the entry point of
    // that id, whose C signature (nvapi.h) is the type it is turned into.
    let initialize = unsafe {
        std::mem::transmute::<*mut c_void, Initialize>(entry(
            nvapi::NVAPI_INITIALIZE,
            "NvAPI_Initialize",
        )?)
    };
    let enum_gpus = unsafe {
        std::mem::transmute::<*mut c_void, EnumPhysicalGpus>(entry(
            nvapi::NVAPI_ENUM_PHYSICAL_GPUS,
            "NvAPI_EnumPhysicalGPUs",
        )?)
    };
    let connected_ids = unsafe {
        std::mem::transmute::<*mut c_void, GetConnectedDisplayIds>(entry(
            nvapi::NVAPI_GPU_GET_CONNECTED_DISPLAY_IDS,
            "NvAPI_GPU_GetConnectedDisplayIds",
        )?)
    };
    let enum_grids = unsafe {
        std::mem::transmute::<*mut c_void, EnumDisplayGrids>(entry(
            nvapi::NVAPI_MOSAIC_ENUM_DISPLAY_GRIDS,
            "NvAPI_Mosaic_EnumDisplayGrids",
        )?)
    };
    Ok(Nvapi {
        library,
        initialize,
        enum_gpus,
        connected_ids,
        enum_grids,
    })
}

/// `NvAPI_Initialize`.
#[cfg_attr(test, mutants::skip)] // Windows glue
fn initialise(nvapi: &Nvapi) -> Result<(), String> {
    // SAFETY: NvAPI_Initialize takes nothing; it may be called again.
    nvapi::status(unsafe { (nvapi.initialize)() }, "NvAPI_Initialize")
}

/// Every NVIDIA GPU's handle.
#[cfg_attr(test, mutants::skip)] // Windows glue
fn gpus(nvapi: &Nvapi) -> Result<Vec<*mut c_void>, String> {
    let mut handles = [std::ptr::null_mut::<c_void>(); nvapi::MAX_PHYSICAL_GPUS];
    let mut count = 0_u32;
    // SAFETY: the array holds NVAPI_MAX_PHYSICAL_GPUS handles, as the call
    // expects; both pointers outlive the call.
    let code = unsafe { (nvapi.enum_gpus)(handles.as_mut_ptr(), &mut count) };
    nvapi::status(code, "NvAPI_EnumPhysicalGPUs")?;
    let count = (count as usize).min(handles.len());
    Ok(handles[..count].to_vec())
}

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

/// The NVIDIA driver's `nvapi64.dll`, by its full path in System32, when
/// it is there (a box without it has no NVIDIA screen to ask about: no
/// error).
#[cfg_attr(test, mutants::skip)] // Windows glue
fn nvapi_path() -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot")?;
    let path = Path::new(&root).join("System32").join("nvapi64.dll");
    path.is_file().then_some(path)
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

/// Every display each NVIDIA GPU reports connected.
#[cfg_attr(test, mutants::skip)] // Windows glue
fn connected_ids(nvapi: &Nvapi) -> Result<Vec<NvGpuDisplayIds>, String> {
    let mut all = Vec::new();
    for gpu in gpus(nvapi)? {
        let mut count = 0_u32;
        // SAFETY: a null array asks only for the count.
        let code = unsafe { (nvapi.connected_ids)(gpu, std::ptr::null_mut(), &mut count, 0) };
        nvapi::status(code, "NvAPI_GPU_GetConnectedDisplayIds (count)")?;
        let wanted = (count as usize).min(MAX_LISTED);
        if wanted == 0 {
            continue;
        }
        let mut ids = vec![NvGpuDisplayIds::for_query(); wanted];
        let mut count = wanted as u32;
        // SAFETY: `ids` holds `count` elements, each with its version set;
        // both pointers outlive the call.
        let code = unsafe { (nvapi.connected_ids)(gpu, ids.as_mut_ptr(), &mut count, 0) };
        nvapi::status(code, "NvAPI_GPU_GetConnectedDisplayIds")?;
        ids.truncate((count as usize).min(wanted));
        all.extend(ids);
    }
    Ok(all)
}

/// The Mosaic (Surround) grids.
#[cfg_attr(test, mutants::skip)] // Windows glue
fn grids(nvapi: &Nvapi) -> Result<Vec<NvMosaicGridTopoV2>, String> {
    let mut count = 0_u32;
    // SAFETY: a null array asks only for the count.
    let code = unsafe { (nvapi.enum_grids)(std::ptr::null_mut(), &mut count) };
    nvapi::status(code, "NvAPI_Mosaic_EnumDisplayGrids (count)")?;
    let wanted = (count as usize).min(MAX_LISTED);
    if wanted == 0 {
        return Ok(Vec::new());
    }
    let mut grids = vec![NvMosaicGridTopoV2::for_query(); wanted];
    let mut count = wanted as u32;
    // SAFETY: `grids` holds `count` elements, each with its version set;
    // both pointers outlive the call.
    let code = unsafe { (nvapi.enum_grids)(grids.as_mut_ptr(), &mut count) };
    nvapi::status(code, "NvAPI_Mosaic_EnumDisplayGrids")?;
    grids.truncate((count as usize).min(wanted));
    Ok(grids)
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
    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn nvidia(&self) -> Option<NvidiaRaw> {
        let path = nvapi_path()?;
        let mut session = NVAPI.lock().unwrap_or_else(|e| e.into_inner());
        let nvapi = match session.ready(Instant::now(), || load(&path), initialise) {
            Ok(nvapi) => nvapi,
            Err(why) => {
                return Some(NvidiaRaw {
                    connected: Err(why.clone()),
                    grids: Err(why),
                });
            }
        };
        let raw = NvidiaRaw {
            connected: connected_ids(nvapi),
            grids: grids(nvapi),
        };
        if raw.connected.is_err() || raw.grids.is_err() {
            session.reset();
        }
        Some(raw)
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
            // error is cleared first, so a failure with none reads 0.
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
