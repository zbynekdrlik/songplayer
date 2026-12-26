//! #423: which NDI library is opened at the start, and what the status says
//! about it. When the setting names nstack and it cannot be opened, the closed
//! library is used: a missing file must not take `SP-program` off the network.

use serde::Serialize;
use sp_core::ndi_library::{
    NSTACK_FILE, NdiLibrary, SETTING_NDI_LIBRARY, ndi_library, nstack_keeps_the_networks,
};
use sp_ndi::{NdiError, NdiLib};
use tracing::{error, info, warn};

use super::run::NdiShared;

/// The library in use (`ndi.runtime.library` of `GET /api/v1/program`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LibraryStatus {
    /// `ndi` or `nstack`.
    pub name: &'static str,
    /// What the library calls itself.
    pub version: Option<String>,
    /// Why nstack, which the setting names, is not the one in use.
    pub nstack_error: Option<String>,
}

/// Open the library `wanted` names; the closed one when nstack fails, or is
/// one that would bring NDI onto the Dante network.
pub fn choose<L>(
    wanted: NdiLibrary,
    nstack: impl FnOnce() -> Result<L, NdiError>,
    ndi: impl FnOnce() -> Result<L, NdiError>,
    version: impl Fn(&L) -> Option<String>,
) -> Result<(L, LibraryStatus), NdiError> {
    let mut nstack_error = None;
    if wanted == NdiLibrary::Nstack {
        match nstack() {
            Ok(lib) => {
                let version = version(&lib);
                if nstack_keeps_the_networks(version.as_deref().unwrap_or_default()) {
                    let status = LibraryStatus {
                        name: NdiLibrary::Nstack.as_str(),
                        version,
                        nstack_error,
                    };
                    return Ok((lib, status));
                }
                nstack_error = Some(format!(
                    "its version {version:?} does not keep NDI to the allowed networks (0.4.0 or newer does)"
                ));
            }
            Err(e) => nstack_error = Some(e.to_string()),
        }
    }
    let lib = ndi()?;
    let status = LibraryStatus {
        name: NdiLibrary::Ndi.as_str(),
        version: version(&lib),
        nstack_error,
    };
    Ok((lib, status))
}

/// One note of the library about a stream (`nstack_log`), into the log.
fn note(wrong: bool, text: &str) {
    if wrong {
        warn!("nstack: {text}");
    } else {
        info!("nstack: {text}");
    }
}

/// Open the library the setting names (no span yet:
/// [`super::run::spawn_supervisor`] starts it); `None` without one.
#[cfg_attr(test, mutants::skip)] // needs an NDI library (never on Linux CI)
fn open(wanted: NdiLibrary) -> Option<std::sync::Arc<NdiShared>> {
    let opened = choose(
        wanted,
        || NdiLib::open_file(NSTACK_FILE),
        NdiLib::open,
        NdiLib::version,
    );
    match opened {
        Ok((lib, status)) => {
            lib.tell(note);
            if let Some(e) = &status.nstack_error {
                error!(%e, "nstack is not used — the closed NDI library is used");
            }
            info!(
                library = status.name,
                version = status.version.as_deref().unwrap_or("?"),
                "NDI library opened — the ndi-runtime supervisor starts its span (#357)"
            );
            Some(NdiShared::install(lib, status))
        }
        Err(e) => {
            warn!(%e, "NDI SDK not available — no SP-program, no NDI item");
            None
        }
    }
}

impl crate::playback::PlaybackEngine {
    /// Open the NDI library (Windows). Called once, before the pipelines.
    #[cfg_attr(test, mutants::skip)] // needs an NDI library (never on Linux CI)
    pub async fn open_ndi(&mut self) {
        if !cfg!(windows) {
            return;
        }
        let raw = match crate::db::models::get_setting(&self.pool, SETTING_NDI_LIBRARY).await {
            Ok(raw) => raw,
            Err(e) => {
                warn!(%e, "reading `ndi_library` failed — the closed NDI library is used");
                None
            }
        };
        self.ndi = open(ndi_library(raw.as_deref()));
    }
}

#[cfg(test)]
#[path = "ndi_runtime_open_tests.rs"]
mod tests;
