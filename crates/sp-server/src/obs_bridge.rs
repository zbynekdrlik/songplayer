//! The server's OBS wiring: [`start_obs`] (#219) is `lib::start`'s OBS
//! step — the OBS client (when configured), and what the rest of the server
//! needs from it.
//!
//! #221 L4b deleted the OBS → engine scene bridge (`run_obs_engine_bridge`,
//! `scene_change_commands`, `EngineCommand::SceneChanged`): SongPlayer's own
//! program drives playback (`playback::program_authority`). #221 L5 deleted
//! the OBS follow, L6 the scene detection and transition reader it read
//! (`obs/mod.rs`), and lane 3 the NDI source map with the per-playlist NDI
//! senders.

use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::{RwLock, broadcast, mpsc};
use tracing::info;

use crate::obs;

/// What the server needs from its OBS side.
pub(crate) struct ObsWiring {
    /// The OBS client's command channel; `None` when OBS is not configured.
    pub(crate) cmd_tx: Option<mpsc::Sender<obs::ObsCommand>>,
}

/// Step 7 of `lib::start`: the OBS client, when OBS is configured.
#[cfg_attr(test, mutants::skip)] // startup wiring; the client is tested
pub(crate) async fn start_obs(
    pool: &SqlitePool,
    obs_state: &Arc<RwLock<obs::ObsState>>,
    shutdown_tx: &broadcast::Sender<()>,
) -> Result<ObsWiring, sqlx::Error> {
    let Some(config) = obs::load_obs_config(pool).await? else {
        return Ok(ObsWiring { cmd_tx: None });
    };
    let client = obs::ObsClient::spawn(config, obs_state.clone(), shutdown_tx.subscribe());
    info!("OBS WebSocket client started");
    Ok(ObsWiring {
        cmd_tx: Some(client.cmd_sender()),
    })
}
