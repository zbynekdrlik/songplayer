//! #357: the NDI runtime's life, apart from the loaded library.
//!
//! [`NdiLib`] is the DLL and its symbols, opened once for the process.
//! [`NdiRuntime`] is one `NDIlib_initialize` … `NDIlib_destroy` span on it:
//! [`NdiRuntime::start`] initializes, the last `Arc`'s drop destroys.
//!
//! Every holder of NDI objects (the send backend, the receive backend, the
//! source finder) keeps an `Arc<NdiRuntime>`. So `NDIlib_destroy` runs only
//! once the last sender, receiver, FrameSync and finder are gone, and a new
//! runtime can only start after it: a new `SP-program` sender never lives
//! beside the old one (#60's same-name trap). The NDI runtime binds the PC's
//! addresses at its initialize and never again, while a destroy + initialize
//! in the same process binds the current ones (proven on a hosted runner,
//! run 50334437980), so a new span is how NDI follows the network (#357,
//! the owner's ROZHODNUTÉ of 18.12.2026).

use std::ops::Deref;
use std::sync::Arc;

use tracing::{error, info};

use crate::error::NdiError;
use crate::ndi_sdk::{FnDestroy, FnInitialize, NdiLib};
use crate::network_ready;

/// One initialized span of the NDI runtime: `NDIlib_initialize` succeeded,
/// and `NDIlib_destroy` runs once when this is dropped. Built over the two
/// entry points alone, so the pairing is tested with fakes.
pub(crate) struct Initialized {
    destroy: FnDestroy,
}

impl Initialized {
    /// `initialize()`; its `false` is [`NdiError::InitFailed`] with nothing
    /// to destroy.
    pub(crate) fn begin(initialize: FnInitialize, destroy: FnDestroy) -> Result<Self, NdiError> {
        // SAFETY: the NDI SDK's own `NDIlib_initialize`, resolved from the
        // loaded library (or a test's fake of the same signature).
        if unsafe { initialize() } {
            Ok(Self { destroy })
        } else {
            Err(NdiError::InitFailed)
        }
    }
}

impl Drop for Initialized {
    fn drop(&mut self) {
        // SAFETY: `begin` initialized this span, and it ends exactly once
        // here. Every NDI object of the span is gone: each holds the
        // `Arc<NdiRuntime>` this lives in.
        unsafe { (self.destroy)() }
    }
}

/// One span of the NDI runtime on the process's [`NdiLib`]. Its fields
/// reach the library's entry points (`Deref`); its last drop calls
/// `NDIlib_destroy`.
#[allow(missing_debug_implementations)]
pub struct NdiRuntime {
    // Declared first, so the destroy runs before the library's `Arc` is
    // let go. Held only for its drop.
    #[allow(dead_code)]
    span: Initialized,
    lib: Arc<NdiLib>,
}

impl NdiRuntime {
    /// `NDIlib_initialize()` on `lib`: the runtime binds the PC's addresses
    /// as they are now.
    #[cfg_attr(test, mutants::skip)] // needs a loaded NDI runtime (never on Linux CI)
    pub fn start(lib: Arc<NdiLib>) -> Result<Arc<Self>, NdiError> {
        info!("Calling NDIlib_initialize()");
        let span = Initialized::begin(lib.initialize, lib.destroy)
            .inspect_err(|_| error!("NDIlib_initialize() returned false"))?;
        info!("NDI runtime initialized");
        Ok(Arc::new(Self { span, lib }))
    }

    /// [`Self::start`] after the #60 network-ready wait (at most 60 s for
    /// an address that is not loopback or APIPA), the process's first
    /// start until #357's re-init follows the network on its own.
    #[cfg_attr(test, mutants::skip)] // needs a loaded NDI runtime (never on Linux CI)
    pub fn start_when_network_ready(lib: Arc<NdiLib>) -> Result<Arc<Self>, NdiError> {
        network_ready::wait_for_network_ready();
        Self::start(lib)
    }

    /// The library this span runs on (it stays loaded after the span).
    #[cfg_attr(test, mutants::skip)] // needs a loaded NDI runtime (never on Linux CI)
    pub fn library(&self) -> &Arc<NdiLib> {
        &self.lib
    }
}

impl Deref for NdiRuntime {
    type Target = NdiLib;

    #[cfg_attr(test, mutants::skip)] // needs a loaded NDI runtime (never on Linux CI)
    fn deref(&self) -> &NdiLib {
        &self.lib
    }
}

impl Drop for NdiRuntime {
    #[cfg_attr(test, mutants::skip)] // the log line; `Initialized` destroys
    fn drop(&mut self) {
        info!("Calling NDIlib_destroy() — the last NDI object of the span is gone");
    }
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
