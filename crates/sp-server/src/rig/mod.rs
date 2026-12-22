//! #405: SongPlayer provides dcontroller's rig-service contract, version 2
//! (`docs/rig-service.md`; the contract is dcontroller's
//! `docs/rig-service-contract.md`): the owner watches and sets every rig
//! service in one place, dcontroller's Map.
//!
//! - `GET /api/status` — who, where, how it is ([`status`]);
//! - `GET` / `PUT /api/config` — the settings of the explicit list
//!   ([`config`]) with an `ETag`; a `PUT` takes the whole object with
//!   `If-Match` (missing or stale = 412), a refusal is 400
//!   `{"error": "<field> …"}` with nothing written, a success the config as
//!   it is after it;
//! - `GET /api/schema` — its JSON Schema, from the same tree ([`tree`]);
//! - `GET /api/sources` — the picker lists: none, no field needs one;
//! - `PUT /api/state` — 400: SongPlayer is not switched off from here.
//!
//! The routes sit on the one router (`:8920`, and `:443` with a name), LAN
//! only, behind the Dante guard. No token: the same LAN writes every setting
//! through `/api/v1/settings`.
//!
//! A `PUT` compares, checks and stores under the settings' one write lock
//! (`playlist_fx::WRITES`), through the settings PATCH's own `prepare` and
//! `store`: a Nastavenia save in between makes the `If-Match` stale, and a
//! change takes effect exactly as that save's does. Each applied change is
//! one INFO line: who, the field, before, after.

pub mod caller;
pub mod config;
pub mod status;
pub mod tree;

use std::sync::LazyLock;

use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, State};
use axum::http::header::{CONTENT_TYPE, ETAG, IF_MATCH};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sqlx::SqlitePool;
use tracing::{info, warn};

use crate::AppState;
use caller::Caller;

/// The largest `PUT /api/config` body: 16 outputs take some 3 KiB.
pub const BODY_LIMIT: usize = 64 * 1024;

const STATE_REFUSAL: &str =
    "MediaPlayer je zdroj programu pre celú sálu a odtiaľto sa nevypína (switchable: false)";

/// One id per process start (contract §1.1).
fn run_id() -> &'static str {
    static ID: LazyLock<String> = LazyLock::new(|| format!("{:016x}", rand::random::<u64>()));
    &ID
}

fn refused(status: StatusCode, error: impl Into<String>) -> Response {
    #[derive(Serialize)]
    struct Refusal {
        error: String,
    }
    let error = error.into();
    (status, Json(Refusal { error })).into_response()
}

fn unread(e: &sqlx::Error) -> Response {
    warn!(%e, "rig: reading the settings failed");
    refused(
        StatusCode::INTERNAL_SERVER_ERROR,
        "the settings cannot be read",
    )
}

/// The config as `GET` and a successful `PUT` answer it, with its `ETag`.
fn config_answer(node: &tree::Node) -> Response {
    match serde_json::to_string(&node.config()) {
        Ok(text) => {
            let tag = config::etag(&text);
            ([(ETAG, tag)], json_text(text)).into_response()
        }
        Err(e) => {
            warn!(%e, "rig: writing the config as JSON failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn json_text(text: String) -> Response {
    ([(CONTENT_TYPE, "application/json")], text).into_response()
}

/// `GET /api/status`.
pub async fn get_status(State(state): State<AppState>) -> Response {
    let stored = match config::load(&state.pool).await {
        Ok(stored) => stored,
        Err(e) => return unread(&e),
    };
    // The interface table and the default route are system calls of some ms
    // on Windows.
    let (ifaces, lan) = tokio::task::spawn_blocking(|| {
        let Some(view) = crate::dante_guard::current() else {
            return Default::default(); // the guard logged why
        };
        let ifaces: Vec<_> = view.adapters.iter().map(|i| (i.ip, i.prefix)).collect();
        let route = crate::mdns::default_route_ipv4();
        (ifaces, crate::mdns::lan_ipv4(&view, route))
    })
    .await
    .unwrap_or_default();
    let dante = crate::dante_guard::global().subnets();
    let bus = &state.program_bus;
    let program = bus.status();
    let clocks = crate::playback::gpu_clocks::global();
    let computer = std::env::var("COMPUTERNAME").ok();
    let name = stored
        .get(sp_core::rig::SETTING_RIG_MACHINE_NAME)
        .map(String::as_str);
    let row = state
        .ndi_health_registry
        .snapshots()
        .into_iter()
        .find(|row| Some(row.playlist_id) == program.source);
    let input = bus.input().is_connected();
    let facts = status::Facts {
        run_id: run_id().to_string(),
        now_100ns: crate::playback::wallclock::utc_now_100ns(),
        last_wire_stamp_100ns: program.health.last_wire_stamp_100ns,
        source_problem: status::source_problem(program.source, row.as_ref(), input),
        receivers: program.health.connections,
        degraded_reason: crate::api::program::degraded_reason(bus, &program),
        outputs: bus.outputs().status(),
        outputs_problems: bus.outputs().problems(),
        environment: crate::prod_env::global()
            .current()
            .problems
            .into_iter()
            .map(|p| p.text_sk)
            .collect(),
        gpu_clocks: clocks.current(),
        gpu_hung: clocks.hung(),
        machine_name: sp_core::rig::machine_name(name, computer.as_deref()),
        addresses: status::rig_addresses(&ifaces, lan, &dante),
    };
    Json(status::status(facts)).into_response()
}

/// `GET /api/config`.
pub async fn get_config(State(state): State<AppState>) -> Response {
    match config::load(&state.pool).await {
        Ok(stored) => config_answer(&config::tree(&stored)),
        Err(e) => unread(&e),
    }
}

/// `GET /api/schema`.
pub async fn get_schema(State(state): State<AppState>) -> Response {
    match config::load(&state.pool).await {
        Ok(stored) => Json(config::tree(&stored).schema()).into_response(),
        Err(e) => unread(&e),
    }
}

/// `GET /api/sources`: the picker lists (none) and what kept one from being
/// read.
#[derive(Serialize)]
pub struct Sources {
    pub errors: Vec<String>,
}

pub async fn get_sources() -> Json<Sources> {
    Json(Sources { errors: Vec::new() })
}

/// `PUT /api/state`: always refused; the body is not read.
pub async fn put_state() -> Response {
    refused(StatusCode::BAD_REQUEST, STATE_REFUSAL)
}

/// `PUT /api/config`.
pub async fn put_config(
    State(state): State<AppState>,
    caller: Option<Extension<ConnectInfo<Caller>>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let who = caller::shown(caller.map(|Extension(ConnectInfo(c))| c));
    let body = match body {
        Ok(body) => body,
        Err(e) => return refused(e.status(), format!("config is not read: {e}")),
    };
    let if_match = headers.get(IF_MATCH).and_then(|v| v.to_str().ok());
    match put(&state.pool, if_match, &body, &who).await {
        Ok(node) => config_answer(&node),
        Err(refusal) => {
            let (status, error) = refusal;
            warn!(caller = %who, %status, "rig: a config PUT is refused: {error}");
            refused(status, error)
        }
    }
}

/// A `PUT`'s work; the refusal's status and words else.
async fn put(
    pool: &SqlitePool,
    if_match: Option<&str>,
    body: &[u8],
    who: &str,
) -> Result<tree::Node, (StatusCode, String)> {
    let bad = |why: String| (StatusCode::BAD_REQUEST, why);
    let failed = |why: String| (StatusCode::INTERNAL_SERVER_ERROR, why);
    let held = crate::playback::playlist_fx::WRITES.lock().await;
    let mut stored = config::load(pool)
        .await
        .map_err(|e| failed(e.to_string()))?;
    let now = config::tree(&stored);
    let text = serde_json::to_string(&now.config()).map_err(|e| failed(e.to_string()))?;
    if !config::matches(if_match, &config::etag(&text)) {
        let why =
            "the config changed since it was read (If-Match is missing or stale): read it again";
        return Err((StatusCode::PRECONDITION_FAILED, why.to_string()));
    }
    let changes = now.read(body).map_err(bad)?;
    if changes.is_empty() {
        return Ok(now);
    }
    let sent = config::writes(&stored, &changes).map_err(bad)?;
    let writes = crate::api::settings::prepare(pool, &sent)
        .await
        .map_err(bad)?;
    crate::api::settings::store(pool, &writes, &held)
        .await
        .map_err(failed)?;
    for change in &changes {
        info!(
            caller = %who,
            field = %change.path,
            before = %change.before.stored(),
            after = %change.after.stored(),
            "rig: a setting changed through the rig-service contract"
        );
    }
    // Stored: from here on it is a success. The answer is what was stored,
    // never a second read that could fail and call it refused.
    stored.extend(writes);
    Ok(config::tree(&stored))
}

#[cfg(test)]
#[path = "doc_tests.rs"]
mod doc_tests;
#[cfg(test)]
#[path = "http_tests.rs"]
mod http_tests;
