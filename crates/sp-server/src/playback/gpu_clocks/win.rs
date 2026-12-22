//! #317: the card through NVIDIA's NVML on Windows:
//! `%SystemRoot%\System32\nvml.dll`, the driver's own library, loaded by that
//! full path at run time with `libloading` (as `wall/win.rs` loads NVAPI; no
//! NVIDIA SDK at build time and no process started). A session is
//! `nvmlInit_v2` … `nvmlShutdown`, ended when the card is let go. The
//! signatures, the codes and every decision are `nvml.rs`'s, tested on
//! Linux. Not compiled on the Linux runner, so every fn is `mutants::skip`.

use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::card::{Card, CardError, Clocks, Opened};
use super::nvml::{
    CLOCK_GRAPHICS, CLOCK_MEM, MAX_CLOCKS, NAME_LEN, NvmlMemory, REASONS_ENTRY_POINTS, absent,
    answer, c_text, pick_card,
};

/// `nvmlDevice_t`: an opaque handle, valid for the session.
type Device = *mut c_void;

type NoArgs = unsafe extern "C" fn() -> i32;
type ErrorString = unsafe extern "C" fn(i32) -> *const c_char;
type GetCount = unsafe extern "C" fn(*mut u32) -> i32;
type GetHandle = unsafe extern "C" fn(u32, *mut Device) -> i32;
type GetName = unsafe extern "C" fn(Device, *mut c_char, u32) -> i32;
type GetMemory = unsafe extern "C" fn(Device, *mut NvmlMemory) -> i32;
type GetClock = unsafe extern "C" fn(Device, i32, *mut u32) -> i32;
type GetMemoryClocks = unsafe extern "C" fn(Device, *mut u32, *mut u32) -> i32;
type GetGraphicsClocks = unsafe extern "C" fn(Device, u32, *mut u32, *mut u32) -> i32;
type SetLocked = unsafe extern "C" fn(Device, u32, u32) -> i32;
type ResetLocked = unsafe extern "C" fn(Device) -> i32;
type GetReasons = unsafe extern "C" fn(Device, *mut u64) -> i32;

/// The entry points, from one loaded `nvml.dll`.
struct Dll {
    /// Keeps the DLL, and so every entry point below, loaded.
    #[allow(dead_code)] // held for its Drop only
    library: libloading::Library,
    init: NoArgs,
    shutdown: NoArgs,
    error_string: ErrorString,
    count: GetCount,
    handle: GetHandle,
    name: GetName,
    memory: GetMemory,
    max_clock: GetClock,
    clock: GetClock,
    memory_clocks: GetMemoryClocks,
    graphics_clocks: GetGraphicsClocks,
    lock_graphics: SetLocked,
    lock_memory: SetLocked,
    free_graphics: ResetLocked,
    free_memory: ResetLocked,
    /// What limits the clocks, by the first name of `REASONS_ENTRY_POINTS`
    /// this driver has; none = not asked.
    reasons: Option<(GetReasons, &'static str)>,
}

impl Dll {
    /// Loads `path` (the full System32 path, never a bare name a search
    /// order could resolve elsewhere) and resolves the entry points.
    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn load(path: &Path) -> Result<Self, String> {
        // SAFETY: the file is the NVIDIA driver's own library in System32;
        // loading it runs only its initialisation.
        let library = unsafe { libloading::Library::new(path) }
            .map_err(|e| format!("{} could not be loaded: {e}", path.display()))?;
        macro_rules! entry {
            ($name:literal) => {
                // SAFETY: the field's type is the entry point's C signature
                // in nvml.h (`nvml.rs` lists them).
                unsafe { library.get(concat!($name, "\0").as_bytes()) }
                    .map(|symbol| *symbol)
                    .map_err(|e| format!("nvml.dll has no {}: {e}", $name))?
            };
        }
        let reasons = REASONS_ENTRY_POINTS.iter().find_map(|&name| {
            let symbol = format!("{name}\0");
            // SAFETY: both names have the C signature `GetReasons` in nvml.h
            // (`nvml.rs` lists them); a driver without one answers an error.
            let found = unsafe { library.get::<GetReasons>(symbol.as_bytes()) };
            found.ok().map(|symbol| (*symbol, name))
        });
        Ok(Self {
            reasons,
            init: entry!("nvmlInit_v2"),
            shutdown: entry!("nvmlShutdown"),
            error_string: entry!("nvmlErrorString"),
            count: entry!("nvmlDeviceGetCount_v2"),
            handle: entry!("nvmlDeviceGetHandleByIndex_v2"),
            name: entry!("nvmlDeviceGetName"),
            memory: entry!("nvmlDeviceGetMemoryInfo"),
            max_clock: entry!("nvmlDeviceGetMaxClockInfo"),
            clock: entry!("nvmlDeviceGetClockInfo"),
            memory_clocks: entry!("nvmlDeviceGetSupportedMemoryClocks"),
            graphics_clocks: entry!("nvmlDeviceGetSupportedGraphicsClocks"),
            lock_graphics: entry!("nvmlDeviceSetGpuLockedClocks"),
            lock_memory: entry!("nvmlDeviceSetMemoryLockedClocks"),
            free_graphics: entry!("nvmlDeviceResetGpuLockedClocks"),
            free_memory: entry!("nvmlDeviceResetMemoryLockedClocks"),
            library,
        })
    }

    /// `code`, the answer of `call`, in NVML's own words.
    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn answer(&self, code: i32, call: &str) -> Result<(), CardError> {
        answer(code, call, || {
            // SAFETY: nvmlErrorString takes any code, needs no session and
            // answers a static NUL-terminated string.
            let text = unsafe { (self.error_string)(code) };
            if text.is_null() {
                return "no text".to_string();
            }
            // SAFETY: not null, see above.
            unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        })
    }
}

/// An initialised NVML, shut down when the last user of it is gone.
struct Session(Dll);

impl Drop for Session {
    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn drop(&mut self) {
        // SAFETY: pairs the successful nvmlInit_v2 that made this session.
        let code = unsafe { (self.0.shutdown)() };
        if let Err(e) = self.0.answer(code, "nvmlShutdown") {
            tracing::debug!(why = e.why(), "gpu clocks: NVML was not shut down");
        }
    }
}

/// One card of the session.
struct NvmlCard {
    session: Arc<Session>,
    device: Device,
    name: String,
    memory_bytes: u64,
}

impl NvmlCard {
    /// The card at `index` of NVML's list.
    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn at(session: &Arc<Session>, index: u32) -> Result<Self, CardError> {
        let dll = &session.0;
        let mut device: Device = std::ptr::null_mut();
        // SAFETY: the out pointer outlives the call.
        let code = unsafe { (dll.handle)(index, &mut device) };
        dll.answer(code, "nvmlDeviceGetHandleByIndex_v2")?;
        let mut name = [0_u8; NAME_LEN];
        // SAFETY: the buffer is NAME_LEN bytes and outlives the call.
        let code = unsafe { (dll.name)(device, name.as_mut_ptr().cast(), NAME_LEN as u32) };
        dll.answer(code, "nvmlDeviceGetName")?;
        let mut memory = NvmlMemory::default();
        // SAFETY: `NvmlMemory` is nvmlMemory_t; it outlives the call.
        let code = unsafe { (dll.memory)(device, &mut memory) };
        dll.answer(code, "nvmlDeviceGetMemoryInfo")?;
        Ok(Self {
            session: session.clone(),
            device,
            name: c_text(&name),
            memory_bytes: memory.total,
        })
    }

    /// One clock through `get`.
    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn clock(&self, get: GetClock, kind: i32, call: &str) -> Result<u32, CardError> {
        let mut mhz = 0_u32;
        // SAFETY: the handle is this session's; the out pointer outlives
        // the call.
        let code = unsafe { get(self.device, kind, &mut mhz) };
        self.session.0.answer(code, call)?;
        Ok(mhz)
    }
}

/// A list of clocks `ask` writes: into room for [`MAX_CLOCKS`], its count in
/// and out.
#[cfg_attr(test, mutants::skip)] // Windows glue
fn clock_list(
    dll: &Dll,
    call: &str,
    ask: impl FnOnce(*mut u32, *mut u32) -> i32,
) -> Result<Vec<u32>, CardError> {
    let mut clocks = vec![0_u32; MAX_CLOCKS];
    let mut count = MAX_CLOCKS as u32;
    dll.answer(ask(&mut count, clocks.as_mut_ptr()), call)?;
    clocks.truncate(count as usize);
    Ok(clocks)
}

impl Card for NvmlCard {
    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn name(&self) -> &str {
        &self.name
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn max_graphics(&mut self) -> Result<u32, CardError> {
        let get = self.session.0.max_clock;
        self.clock(get, CLOCK_GRAPHICS, "nvmlDeviceGetMaxClockInfo")
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn memory_clocks(&mut self) -> Result<Vec<u32>, CardError> {
        let dll = &self.session.0;
        clock_list(dll, "nvmlDeviceGetSupportedMemoryClocks", |count, mhz| {
            // SAFETY: `mhz` has room for `*count` values; both outlive the
            // call.
            unsafe { (dll.memory_clocks)(self.device, count, mhz) }
        })
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn graphics_clocks(&mut self, memory_mhz: u32) -> Result<Vec<u32>, CardError> {
        let dll = &self.session.0;
        clock_list(dll, "nvmlDeviceGetSupportedGraphicsClocks", |count, mhz| {
            // SAFETY: as in `memory_clocks`.
            unsafe { (dll.graphics_clocks)(self.device, memory_mhz, count, mhz) }
        })
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn lock_graphics(&mut self, mhz: u32) -> Result<(), CardError> {
        let dll = &self.session.0;
        // SAFETY: the handle is this session's.
        let code = unsafe { (dll.lock_graphics)(self.device, mhz, mhz) };
        dll.answer(code, "nvmlDeviceSetGpuLockedClocks")
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn lock_memory(&mut self, mhz: u32) -> Result<(), CardError> {
        let dll = &self.session.0;
        // SAFETY: the handle is this session's.
        let code = unsafe { (dll.lock_memory)(self.device, mhz, mhz) };
        dll.answer(code, "nvmlDeviceSetMemoryLockedClocks")
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn free_graphics(&mut self) -> Result<(), CardError> {
        let dll = &self.session.0;
        // SAFETY: the handle is this session's.
        let code = unsafe { (dll.free_graphics)(self.device) };
        dll.answer(code, "nvmlDeviceResetGpuLockedClocks")
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn free_memory(&mut self) -> Result<(), CardError> {
        let dll = &self.session.0;
        // SAFETY: the handle is this session's.
        let code = unsafe { (dll.free_memory)(self.device) };
        dll.answer(code, "nvmlDeviceResetMemoryLockedClocks")
    }

    #[cfg_attr(test, mutants::skip)] // Windows glue
    fn clocks(&mut self) -> Result<Clocks, CardError> {
        let get = self.session.0.clock;
        let graphics_mhz = self.clock(get, CLOCK_GRAPHICS, "nvmlDeviceGetClockInfo")?;
        let memory_mhz = self.clock(get, CLOCK_MEM, "nvmlDeviceGetClockInfo")?;
        let dll = &self.session.0;
        // A card that cannot say what limits it is read as not throttled.
        let reasons = dll.reasons.and_then(|(get_reasons, call)| {
            let mut bits = 0_u64;
            // SAFETY: the handle is this session's; the out pointer outlives
            // the call.
            let code = unsafe { get_reasons(self.device, &mut bits) };
            dll.answer(code, call).ok().map(|()| bits)
        });
        Ok(Clocks {
            graphics_mhz,
            memory_mhz,
            reasons,
        })
    }
}

/// A crash of the helper (a driver reset faults `nvml.dll`) shows no dialog:
/// it could stand on the wall. SongPlayer logs the exit code.
#[cfg_attr(test, mutants::skip)] // Windows glue
pub fn no_crash_dialog() {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
    };
    // SAFETY: sets a mode of this process only.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
}

/// Ends this process without running any DLL's exit code (`ExitProcess`
/// would, and can wait for a lock the stuck driver call holds).
#[cfg_attr(test, mutants::skip)] // Windows glue
pub fn terminate(code: u32) {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: the current-process pseudo-handle.
    unsafe { TerminateProcess(GetCurrentProcess(), code) };
}

/// `nvml.dll` by its full path in System32, where the driver installs it.
#[cfg_attr(test, mutants::skip)] // Windows glue
fn nvml_path() -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot")?;
    let path = Path::new(&root).join("System32").join("nvml.dll");
    path.is_file().then_some(path)
}

/// The card the compositor runs on.
#[cfg_attr(test, mutants::skip)] // Windows glue
pub fn open() -> Opened {
    match nvml_path() {
        Some(path) => open_from(&path),
        None => Opened::NoNvidia("no nvml.dll in System32: no NVIDIA driver".to_string()),
    }
}

/// The card, through the NVML library at `path`.
#[cfg_attr(test, mutants::skip)] // Windows glue
fn open_from(path: &Path) -> Opened {
    let dll = match Dll::load(path) {
        Ok(dll) => dll,
        Err(why) => return Opened::Failed(why),
    };
    // SAFETY: nvmlInit_v2 takes nothing; `Session` pairs it.
    let code = unsafe { (dll.init)() };
    if let Err(e) = dll.answer(code, "nvmlInit_v2") {
        let why = e.why().to_string();
        return if absent(code) {
            Opened::NoNvidia(why)
        } else {
            Opened::Failed(why)
        };
    }
    let session = Arc::new(Session(dll));
    let mut count = 0_u32;
    // SAFETY: the out pointer outlives the call.
    let code = unsafe { (session.0.count)(&mut count) };
    if let Err(e) = session.0.answer(code, "nvmlDeviceGetCount_v2") {
        return Opened::Failed(e.why().to_string());
    }
    let mut cards = Vec::new();
    let mut failed = None;
    for index in 0..count {
        match NvmlCard::at(&session, index) {
            Ok(card) => cards.push(card),
            // A card that cannot be opened is left out, not the others.
            Err(e) => failed = Some(e.why().to_string()),
        }
    }
    let memory: Vec<u64> = cards.iter().map(|card| card.memory_bytes).collect();
    match (pick_card(&memory), failed) {
        (Some(index), _) => Opened::Card(Box::new(cards.swap_remove(index))),
        (None, Some(why)) => Opened::Failed(why),
        (None, None) => Opened::NoNvidia("the NVIDIA driver lists no card".to_string()),
    }
}
