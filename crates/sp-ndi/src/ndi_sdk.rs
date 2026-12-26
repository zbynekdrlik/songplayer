//! Dynamic loader for the NDI SDK shared library.
//!
//! Uses `libloading` to open the NDI runtime at process start and resolve
//! the sender function pointers we need. No link-time dependency on NDI.

use std::ffi::{CStr, c_char, c_int, c_void};

use libloading::{Library, Symbol};
use tracing::{debug, info, warn};

use crate::error::NdiError;
use crate::receive::RecvFns;
use crate::types::{
    NDIlib_audio_frame_v3_t, NDIlib_find_create_t, NDIlib_find_instance_t, NDIlib_send_create_t,
    NDIlib_send_instance_t, NDIlib_source_t, NDIlib_video_frame_v2_t,
};

// ---------------------------------------------------------------------------
// Function-pointer type aliases (match the NDI SDK C signatures)
// ---------------------------------------------------------------------------

pub(crate) type FnInitialize = unsafe extern "C" fn() -> bool;
pub(crate) type FnDestroy = unsafe extern "C" fn();
type FnSendCreate =
    unsafe extern "C" fn(*const NDIlib_send_create_t) -> *mut NDIlib_send_instance_t;
type FnSendDestroy = unsafe extern "C" fn(*mut NDIlib_send_instance_t);
type FnSendVideoV2 =
    unsafe extern "C" fn(*mut NDIlib_send_instance_t, *const NDIlib_video_frame_v2_t);
type FnSendVideoAsyncV2 =
    unsafe extern "C" fn(*mut NDIlib_send_instance_t, *const NDIlib_video_frame_v2_t);
type FnSendAudioV3 =
    unsafe extern "C" fn(*mut NDIlib_send_instance_t, *const NDIlib_audio_frame_v3_t);
type FnSendGetNoConnections = unsafe extern "C" fn(*mut NDIlib_send_instance_t, u32) -> i32;
// The NDI source finder (`source_finder.rs`).
type FnFindCreateV2 =
    unsafe extern "C" fn(*const NDIlib_find_create_t) -> *mut NDIlib_find_instance_t;
type FnFindWaitForSources = unsafe extern "C" fn(*mut NDIlib_find_instance_t, u32) -> bool;
type FnFindGetCurrentSources =
    unsafe extern "C" fn(*mut NDIlib_find_instance_t, *mut u32) -> *const NDIlib_source_t;
type FnVersion = unsafe extern "C" fn() -> *const c_char;
type FnTold = unsafe extern "C" fn(*mut c_void, c_int, *const c_char);
type FnNstackLog = unsafe extern "C" fn(FnTold, *mut c_void);
type FnFindDestroy = unsafe extern "C" fn(*mut NDIlib_find_instance_t);

/// A C text as a string; `None` for no text.
///
/// # Safety
/// `text` is null or a NUL-terminated text, valid during the call.
unsafe fn text(text: *const c_char) -> Option<String> {
    (!text.is_null()).then(|| {
        // SAFETY: not null, and the caller's promise.
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    })
}

/// [`NdiLib::tell`]'s end of `nstack_log`.
///
/// # Safety
/// `context` is a `fn(bool, &str)` and `said` as for [`text`].
unsafe extern "C" fn told(context: *mut c_void, wrong: c_int, said: *const c_char) {
    // SAFETY: `tell` gave this very pointer; the text is valid for the call.
    unsafe {
        let note = std::mem::transmute::<*mut c_void, fn(bool, &str)>(context);
        if let Some(said) = text(said) {
            note(wrong != 0, &said);
        }
    }
}

// ---------------------------------------------------------------------------
// NdiLib — owns the library handle and resolved function pointers
// ---------------------------------------------------------------------------

/// Loaded NDI SDK with resolved sender function pointers.
///
/// #357: opening it initializes nothing. One `NDIlib_initialize` …
/// `NDIlib_destroy` span is an [`crate::NdiRuntime`] on it; the library
/// stays loaded across spans, for the life of the process.
#[allow(missing_debug_implementations)]
pub struct NdiLib {
    // Keep the library alive so function pointers remain valid.
    _library: Library,
    pub(crate) initialize: FnInitialize,
    pub(crate) destroy: FnDestroy,
    pub(crate) send_create: FnSendCreate,
    pub(crate) send_destroy: FnSendDestroy,
    pub(crate) send_send_video_v2: FnSendVideoV2,
    pub(crate) send_send_video_async_v2: FnSendVideoAsyncV2,
    pub(crate) send_send_audio_v3: FnSendAudioV3,
    pub(crate) send_get_no_connections: FnSendGetNoConnections,
    // The source finder (`source_finder.rs`).
    pub(crate) find_create_v2: FnFindCreateV2,
    pub(crate) find_wait_for_sources: FnFindWaitForSources,
    pub(crate) find_get_current_sources: FnFindGetCurrentSources,
    pub(crate) find_destroy: FnFindDestroy,
    /// #212: the receive + FrameSync entry points, or `None` when this runtime
    /// lacks them (the senders keep working; nothing can be received).
    pub(crate) recv: Option<RecvFns>,
}

// SAFETY: The function pointers are loaded from a shared library and are
// valid for the lifetime of `_library`. NDI SDK functions are thread-safe
// when used on different sender instances.
unsafe impl Send for NdiLib {}
unsafe impl Sync for NdiLib {}

impl NdiLib {
    /// Open the NDI runtime library and resolve all required symbols.
    ///
    /// Search order:
    /// 1. `NDI_RUNTIME_DIR_V6` environment variable
    /// 2. `NDI_RUNTIME_DIR_V5` environment variable
    /// 3. System library search path (default `libloading` behaviour)
    ///
    /// #357: no `NDIlib_initialize()` here — [`crate::NdiRuntime::start`]
    /// does it, as often as NDI must bind the PC's addresses again.
    pub fn open() -> Result<Self, NdiError> {
        Self::on(Self::open_library()?)
    }

    /// #423: the same functions of the library in the file `path`, and of
    /// no other.
    pub fn open_file(path: &str) -> Result<Self, NdiError> {
        // SAFETY: loading a library runs its start code; the caller names
        // nstack's own file.
        let library = unsafe { Library::new(path) }
            .map_err(|e| NdiError::LibraryNotFound(format!("{path}: {e}")))?;
        info!("Loaded NDI library from: {path}");
        Self::on(library)
    }

    /// Resolve the functions on an opened library.
    fn on(library: Library) -> Result<Self, NdiError> {
        // SAFETY: we resolve well-known NDI SDK symbols whose signatures are
        // defined by the NDI SDK C headers.
        unsafe {
            let initialize = Self::resolve::<FnInitialize>(&library, b"NDIlib_initialize\0")?;
            let destroy = Self::resolve::<FnDestroy>(&library, b"NDIlib_destroy\0")?;
            let send_create = Self::resolve::<FnSendCreate>(&library, b"NDIlib_send_create\0")?;
            let send_destroy = Self::resolve::<FnSendDestroy>(&library, b"NDIlib_send_destroy\0")?;
            let send_send_video_v2 =
                Self::resolve::<FnSendVideoV2>(&library, b"NDIlib_send_send_video_v2\0")?;
            let send_send_video_async_v2 = Self::resolve::<FnSendVideoAsyncV2>(
                &library,
                b"NDIlib_send_send_video_async_v2\0",
            )?;
            let send_send_audio_v3 =
                Self::resolve::<FnSendAudioV3>(&library, b"NDIlib_send_send_audio_v3\0")?;
            let send_get_no_connections = Self::resolve::<FnSendGetNoConnections>(
                &library,
                b"NDIlib_send_get_no_connections\0",
            )?;
            // The source finder (`source_finder.rs`).
            let find_create_v2 =
                Self::resolve::<FnFindCreateV2>(&library, b"NDIlib_find_create_v2\0")?;
            let find_wait_for_sources =
                Self::resolve::<FnFindWaitForSources>(&library, b"NDIlib_find_wait_for_sources\0")?;
            let find_get_current_sources = Self::resolve::<FnFindGetCurrentSources>(
                &library,
                b"NDIlib_find_get_current_sources\0",
            )?;
            let find_destroy = Self::resolve::<FnFindDestroy>(&library, b"NDIlib_find_destroy\0")?;
            // #212: the receive half is OPTIONAL — a missing symbol must never
            // cost the sender (`SP-program`, SongPlayer's one NDI output).
            let recv = match Self::resolve_recv(&library) {
                Ok(fns) => Some(fns),
                Err(e) => {
                    warn!(%e, "NDI receive / FrameSync symbols missing — nothing can be received");
                    None
                }
            };

            Ok(Self {
                _library: library,
                initialize,
                destroy,
                send_create,
                send_destroy,
                send_send_video_v2,
                send_send_video_async_v2,
                send_send_audio_v3,
                send_get_no_connections,
                find_create_v2,
                find_wait_for_sources,
                find_get_current_sources,
                find_destroy,
                recv,
            })
        }
    }

    /// #212: resolve the receive + FrameSync symbols (all or none).
    ///
    /// # Safety
    /// The type aliases in `receive.rs` match the SDK headers' C signatures.
    #[cfg_attr(test, mutants::skip)] // needs a loaded NDI runtime
    unsafe fn resolve_recv(library: &Library) -> Result<RecvFns, NdiError> {
        use crate::receive::*;
        unsafe {
            Ok(RecvFns {
                recv_create_v3: Self::resolve::<FnRecvCreateV3>(
                    library,
                    b"NDIlib_recv_create_v3\0",
                )?,
                recv_destroy: Self::resolve::<FnRecvDestroy>(library, b"NDIlib_recv_destroy\0")?,
                recv_get_no_connections: Self::resolve::<FnRecvGetNoConnections>(
                    library,
                    b"NDIlib_recv_get_no_connections\0",
                )?,
                framesync_create: Self::resolve::<FnFramesyncCreate>(
                    library,
                    b"NDIlib_framesync_create\0",
                )?,
                framesync_destroy: Self::resolve::<FnFramesyncDestroy>(
                    library,
                    b"NDIlib_framesync_destroy\0",
                )?,
                framesync_capture_video: Self::resolve::<FnFramesyncCaptureVideo>(
                    library,
                    b"NDIlib_framesync_capture_video\0",
                )?,
                framesync_free_video: Self::resolve::<FnFramesyncFreeVideo>(
                    library,
                    b"NDIlib_framesync_free_video\0",
                )?,
                framesync_capture_audio: Self::resolve::<FnFramesyncCaptureAudio>(
                    library,
                    b"NDIlib_framesync_capture_audio\0",
                )?,
                framesync_free_audio: Self::resolve::<FnFramesyncFreeAudio>(
                    library,
                    b"NDIlib_framesync_free_audio\0",
                )?,
            })
        }
    }

    /// #423: what the library calls itself (`NDIlib_version`).
    #[cfg_attr(test, mutants::skip)] // needs a loaded NDI runtime
    pub fn version(&self) -> Option<String> {
        // SAFETY: `const char* NDIlib_version(void)`; the text is the
        // library's own, for as long as it is loaded.
        unsafe {
            let version = Self::resolve::<FnVersion>(&self._library, b"NDIlib_version\0").ok()?;
            text(version())
        }
    }

    /// #423: from now on `note` gets the library's own notes (nstack's
    /// `nstack_log`: whether something is wrong, and the text), on the
    /// library's threads. The closed library has none: nothing happens.
    #[cfg_attr(test, mutants::skip)] // needs a loaded NDI runtime
    pub fn tell(&self, note: fn(bool, &str)) {
        // SAFETY: nstack's signature (songplayer#423); `told` takes the
        // context back as the function pointer it is.
        unsafe {
            if let Ok(log) = Self::resolve::<FnNstackLog>(&self._library, b"nstack_log\0") {
                log(told, note as *mut c_void);
            }
        }
    }

    /// #415: the raw capture entry points, resolved when a recorder asks for
    /// them (`capture.rs`): SongPlayer never does.
    #[cfg_attr(test, mutants::skip)] // needs a loaded NDI runtime
    pub(crate) fn capture_fns(&self) -> Result<crate::capture::CaptureFns, NdiError> {
        let library = &self._library;
        // SAFETY: the aliases in `capture.rs` match the SDK headers.
        unsafe {
            Ok(crate::capture::CaptureFns {
                capture: Self::resolve(library, b"NDIlib_recv_capture_v2\0")?,
                free_video: Self::resolve(library, b"NDIlib_recv_free_video_v2\0")?,
                free_audio: Self::resolve(library, b"NDIlib_recv_free_audio_v2\0")?,
                performance: Self::resolve(library, b"NDIlib_recv_get_performance\0")?,
            })
        }
    }

    /// Try to open the NDI shared library from known locations.
    fn open_library() -> Result<Library, NdiError> {
        let candidates = Self::library_candidates();
        let mut last_err = String::new();

        for path in &candidates {
            debug!("Trying NDI library: {path}");
            match unsafe { Library::new(path) } {
                Ok(lib) => {
                    info!("Loaded NDI library from: {path}");
                    return Ok(lib);
                }
                Err(e) => {
                    debug!("Failed to load {path}: {e}");
                    last_err = format!("{path}: {e}");
                }
            }
        }

        Err(NdiError::LibraryNotFound(last_err))
    }

    /// Build a list of candidate library paths to try.
    fn library_candidates() -> Vec<String> {
        let mut candidates = Vec::new();

        // Environment-variable paths first.
        for env_var in ["NDI_RUNTIME_DIR_V6", "NDI_RUNTIME_DIR_V5"] {
            if let Ok(dir) = std::env::var(env_var) {
                let lib_name = Self::platform_lib_name();
                let full = format!("{dir}/{lib_name}");
                // On Windows backslash is fine too.
                let full_win = format!("{dir}\\{lib_name}");
                candidates.push(full);
                if cfg!(windows) {
                    candidates.push(full_win);
                }
            }
        }

        // Fallback: bare library name — relies on system search path.
        if cfg!(windows) {
            candidates.push("Processing.NDI.Lib.x64.dll".to_string());
        } else {
            candidates.push("libndi.so.6".to_string());
            candidates.push("libndi.so.5".to_string());
            candidates.push("libndi.so".to_string());
        }

        candidates
    }

    /// Platform-specific library file name.
    fn platform_lib_name() -> &'static str {
        if cfg!(windows) {
            "Processing.NDI.Lib.x64.dll"
        } else {
            "libndi.so.6"
        }
    }

    /// Resolve a single symbol from the loaded library.
    ///
    /// # Safety
    /// Caller must ensure `T` matches the actual symbol's signature.
    unsafe fn resolve<T: Copy>(library: &Library, name: &[u8]) -> Result<T, NdiError> {
        let symbol_name = String::from_utf8_lossy(&name[..name.len() - 1]); // strip NUL for display
        let sym: Symbol<'_, T> = unsafe {
            library
                .get(name)
                .map_err(|_| NdiError::SymbolNotFound(symbol_name.to_string()))?
        };
        Ok(*sym)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    static NOTES: Mutex<Vec<(bool, String)>> = Mutex::new(Vec::new());

    fn note(wrong: bool, text: &str) {
        NOTES.lock().unwrap().push((wrong, text.to_string()));
    }

    /// #423: what nstack says reaches the note as it was said; a call with
    /// no text is no note.
    #[test]
    fn a_libraries_note_comes_with_its_weight_and_its_text() {
        let context = note as *mut c_void;
        // SAFETY: the context is `note`, the texts are C texts or null.
        unsafe {
            told(context, 0, c"a receiver came".as_ptr());
            told(context, 1, c"a receiver is slow".as_ptr());
            told(context, 1, std::ptr::null());
        }
        assert_eq!(
            *NOTES.lock().unwrap(),
            [
                (false, "a receiver came".to_string()),
                (true, "a receiver is slow".to_string())
            ]
        );
    }
}
