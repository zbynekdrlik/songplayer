//! #414: NVAPI on Windows, in the helper process only (`nvapi_helper.rs`):
//! `%SystemRoot%\System32\nvapi64.dll`, loaded by that full path at run time
//! with `libloading` (no NVIDIA SDK at build time), every entry point reached
//! through its one export `nvapi_QueryInterface`; a box without that file
//! reads "no NVIDIA". Loaded once and kept, initialised again after a read
//! that answered a non-OK status, a failed load or initialise answered from
//! memory for 60 s (`nvapi::Session`); its connected displays and its grids
//! are two reads, one failing never discards the other. It only reads. The
//! structures and every decision are tested on Linux; not compiled there, so
//! every fn is `mutants::skip`.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::nvapi::{self, NvGpuDisplayIds, NvMosaicGridTopoV2, Session};
use super::read::NvidiaRaw;

type QueryInterface = unsafe extern "C" fn(u32) -> *mut c_void;
type Initialize = unsafe extern "C" fn() -> i32;
type EnumPhysicalGpus = unsafe extern "C" fn(*mut *mut c_void, *mut u32) -> i32;
type GetConnectedDisplayIds =
    unsafe extern "C" fn(*mut c_void, *mut NvGpuDisplayIds, *mut u32, u32) -> i32;
type EnumDisplayGrids = unsafe extern "C" fn(*mut NvMosaicGridTopoV2, *mut u32) -> i32;

/// The most displays one GPU's list, or the grid list, is read for.
const MAX_LISTED: usize = 64;

/// The NVAPI entry points the check calls, from one loaded `nvapi64.dll`.
pub struct Nvapi {
    /// Keeps the DLL, and so every entry point below, loaded.
    #[allow(dead_code)] // held for its Drop only
    library: libloading::Library,
    initialize: Initialize,
    enum_gpus: EnumPhysicalGpus,
    connected_ids: GetConnectedDisplayIds,
    enum_grids: EnumDisplayGrids,
}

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

/// The NVIDIA driver's `nvapi64.dll`, by its full path in System32, when
/// it is there (a box without it has no NVIDIA screen to ask about: no
/// error).
#[cfg_attr(test, mutants::skip)] // Windows glue
fn nvapi_path() -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot")?;
    let path = Path::new(&root).join("System32").join("nvapi64.dll");
    path.is_file().then_some(path)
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

/// One read over the helper's `session`; `None` = no NVIDIA driver.
#[cfg_attr(test, mutants::skip)] // Windows glue
pub fn read(session: &mut Session<Nvapi>) -> Option<NvidiaRaw> {
    let path = nvapi_path()?;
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
