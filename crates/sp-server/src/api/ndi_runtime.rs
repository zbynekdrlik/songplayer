//! #357: the `ndi-runtime` supervisor over HTTP, for the live A/B on
//! resolume-snv (design comment 7857136813): never automatic, never a
//! setting.
//!
//! - `POST /api/v1/program/ndi-reinit` asks for one re-init of the NDI
//!   runtime (the sender, the input and the finder let their objects go, a
//!   new span binds the PC's addresses of this moment, they build again):
//!   `202` with the supervisor's status; `503` without the NDI SDK or once
//!   the process is stopping.
//! - `GET /api/v1/program/ndi-runtime`: the supervisor's status (`state`,
//!   `epoch`, `reinits`, `last_reason`, `last_gap_ms`, `start_failures`);
//!   `503` without the NDI SDK.

use axum::Json;
use axum::http::StatusCode;

use crate::playback::ndi_runtime::run::{RuntimeControl, RuntimeStatus, installed};

/// The supervisor's control, once the NDI library is open.
#[cfg_attr(test, mutants::skip)] // the cell is set only with the NDI runtime: `None` in every test
fn control() -> Option<&'static RuntimeControl> {
    installed().map(|ndi| &ndi.control)
}

/// `POST /api/v1/program/ndi-reinit`.
pub async fn post_ndi_reinit() -> Result<(StatusCode, Json<RuntimeStatus>), StatusCode> {
    reinit(control())
}

/// `GET /api/v1/program/ndi-runtime`.
pub async fn get_ndi_runtime() -> Result<Json<RuntimeStatus>, StatusCode> {
    status(control())
}

/// Ask `control` for a re-init: `202` + its status, `503` without one or
/// once stopped.
pub(crate) fn reinit(
    control: Option<&RuntimeControl>,
) -> Result<(StatusCode, Json<RuntimeStatus>), StatusCode> {
    let control = control.ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    if !control.request("api") {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    tracing::info!("api: an NDI runtime re-init was asked (#357 live A/B)");
    Ok((StatusCode::ACCEPTED, Json(control.status())))
}

/// `control`'s status, `503` without one.
pub(crate) fn status(control: Option<&RuntimeControl>) -> Result<Json<RuntimeStatus>, StatusCode> {
    control
        .map(|c| Json(c.status()))
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)
}

#[cfg(test)]
#[path = "ndi_runtime_tests.rs"]
mod tests;
