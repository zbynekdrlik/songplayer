//! #229: the settings API — `GET /api/v1/settings` (every stored setting) and
//! `PATCH /api/v1/settings` (a flat map of settings to write).
//!
//! - GET masks every secret setting: one on `sp_core::config::SECRET_SETTINGS`
//!   or named like one (`_key`, `_token`, `_password`, `_secret`, so a retired
//!   credential still in a node's database is masked too,
//!   `is_secret_setting`) reads as `SECRET_MASK`. `peers` shows each peer's
//!   key and Cloudflare secret as the mask (`peer::config::shown_peers`). An
//!   empty or blank value reads as stored: it reveals nothing, and the form
//!   shows an empty field.
//! - A PATCH value exactly `SECRET_MASK` for a masked setting keeps the stored
//!   value: nothing is written for it, and the exchange checks do not count
//!   it as sent. Any other value replaces the stored one; `""` clears it. A
//!   masked peer sent back inside `peers` takes the stored peer's secrets,
//!   but only while its `base_url` (for the Cloudflare secret also its
//!   `cf_client_id`) is the stored one (`peer::config::unmask_peers`).
//! - An exchange setting that does not hold (`node_name`, `peer_api_key`,
//!   `peers`: `peer::config::checked`) refuses the whole PATCH with 400 and
//!   the reason, before anything is written. The reason names keys, peers and
//!   positions, never a secret.
//! - #233: `audio_outputs_stamp` / `audio_network_rate` are checked by
//!   `playback::audio_out_config::checked`: a bad value refuses the whole
//!   PATCH (400, the reason names the entry and the field, never the value),
//!   a good one is stored normalized. #289 step 4: the older versions' keys
//!   `audio_outputs` and `audio_low_latency` are never written
//!   (`sp_core::audio_delay::checked`: 400, reload the page), and the list is
//!   refused until theirs has been moved (`moved_first`).
//!
//! - #229 item C: `paid_ai_enabled` takes `true`, `false` or `""` only
//!   (`paid_ai::checked`); anything else refuses the PATCH (400).
//! - #403: `program_ndi_gain_db` takes `""` or a number of dB from −60 to
//!   +12 (`sp_core::output_gain::checked`); anything else refuses the PATCH.
//! - #364 round 5: a PATCH that sends the AirPlay switch or the PIN and
//!   leaves AirPlay on with no PIN (blank sent, or none stored and none
//!   sent) gets a PIN made in the same write
//!   (`sp_core::screen_share_airplay::pin_from`), so the page reads it back
//!   with its save. A name-only PATCH makes none.
//! - #364 round 6: a PATCH's writes are ONE transaction: all stored or none
//!   (the switch never without the PIN made with it).
//! - #355: `audio_fx_profile` takes `snv`, `pp` or `""` only
//!   (`sp_core::audio_fx_profile::checked`); #358: a PATCH that switches it
//!   INTO `pp` drops the edits made under `pp`, so PP's copy loads afresh.
//!
//! - #404: `web_tls_name` takes `""` or one lower-case host name under a zone,
//!   `acme_cf_token` (a secret) `""` or a token's shape
//!   (`sp_core::web_tls::checked`); anything else refuses the PATCH.
//! - #405: `rig_machine_name` takes `""` or one lower-case host label
//!   (`sp_core::rig::checked`). The rig-service contract's config
//!   (`crate::rig`) is written through [`prepare`] and [`store`] too.
//!
//! The workers read the settings from the database, never through this API,
//! so they always see the secrets in clear.

use std::collections::HashMap;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::Deserialize;
use sp_core::config::{SECRET_MASK, SETTING_AUDIO_OUTPUTS, SETTING_PEERS, is_secret_setting};
use sqlx::{Row, SqlitePool};
use tracing::warn;

use crate::AppState;

/// A PATCH body. No `Debug`: the map carries secrets in clear.
#[derive(Deserialize)]
pub struct UpdateSettingsRequest {
    #[serde(flatten)]
    pub settings: HashMap<String, String>,
}

/// Whether GET masks `key`: a secret setting whole, `peers` the secrets in it.
fn masked(key: &str) -> bool {
    key == SETTING_PEERS || is_secret_setting(key)
}

/// `value` of `key` as GET shows it: an empty (or blank) value and a setting
/// that is not masked as stored, `peers` with each peer's secrets masked, any
/// other masked setting as [`SECRET_MASK`].
pub fn shown(key: &str, value: String) -> String {
    if value.trim().is_empty() || !masked(key) {
        value
    } else if key == SETTING_PEERS {
        crate::peer::config::shown_peers(&value)
    } else {
        SECRET_MASK.to_string()
    }
}

/// A PATCH value that keeps the stored one: exactly the mask, for a masked
/// setting.
fn keeps_stored(key: &str, value: &str) -> bool {
    value == SECRET_MASK && masked(key)
}

/// The `(key, value)` writes of a PATCH, in key order, or why it is refused
/// (then nothing may be written). A kept setting (`keeps_stored`) is left
/// out, and the exchange checks see only the settings really sent: a `peers`
/// kept on the mask must not spare a `node_name` the check against the
/// stored peers.
pub async fn prepare(
    pool: &SqlitePool,
    incoming: &HashMap<String, String>,
) -> Result<Vec<(String, String)>, String> {
    prepare_with(pool, incoming, || {
        sp_core::screen_share_airplay::pin_from(rand::random())
    })
    .await
}

/// [`prepare`] with the PIN maker a test chooses.
pub async fn prepare_with(
    pool: &SqlitePool,
    incoming: &HashMap<String, String>,
    fresh_pin: impl FnOnce() -> String,
) -> Result<Vec<(String, String)>, String> {
    let sent: HashMap<String, String> = incoming
        .iter()
        .filter(|(key, value)| !keeps_stored(key, value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if sent.contains_key(SETTING_AUDIO_OUTPUTS) {
        moved_first(pool).await?; // #289
    }
    let mut keys: Vec<&String> = sent.keys().collect();
    keys.sort();
    let mut writes = Vec::new();
    for key in keys {
        let value = crate::playback::audio_out_config::checked(key, &sent[key])?;
        let value = sp_core::audio_delay::checked(key, &value)?; // #289
        if key == sp_core::config::SETTING_AUDIO_OUTPUTS {
            crate::dante_guard::check_names(pool, &value).await?; // #382
        }
        let value = crate::paid_ai::checked(key, &value)?;
        let value = sp_core::ai_tasks::checked_setting(key, &value)?; // #321
        let value = sp_core::config::checked_retired_remote(key, &value)?; // #410
        let value = sp_core::audio_fx_profile::checked(key, &value)?; // #355
        let value = sp_core::presentation_gain::checked(key, &value)?; // #389
        let value = sp_core::output_gain::checked(key, &value)?; // #403
        let value = sp_core::screen_share_airplay::checked(key, &value)?; // #364
        let value = sp_core::screen_share_cast::checked(key, &value)?; // #429
        let value = sp_core::web_tls::checked(key, &value)?; // #404
        let value = sp_core::rig::checked(key, &value)?; // #405
        let value = crate::downloader::format::checked(key, &value)?;
        let value = crate::peer::config::checked(pool, key, &value, &sent).await?;
        writes.push((key.clone(), value));
    }
    make_airplay_pin(pool, &mut writes, fresh_pin).await;
    Ok(writes)
}

/// #289 step 4: refuse a list while the outputs an older version stored wait
/// for their move (`playback::audio_out_seed`): the new key's presence says
/// that it ran, so they would never come over.
async fn moved_first(pool: &SqlitePool) -> Result<(), String> {
    let stored: Vec<(String, String)> = sqlx::query_as("SELECT key, '' FROM settings")
        .fetch_all(pool)
        .await
        .map_err(|e| format!("reading the stored outputs failed: {e}"))?;
    if sp_core::audio_outputs_save::migration_pending(&stored.into_iter().collect()) {
        return Err(format!(
            "the stored outputs are still being moved to {SETTING_AUDIO_OUTPUTS}: try again in a few seconds"
        ));
    }
    Ok(())
}

/// #364: a PATCH that sends the AirPlay switch or the PIN and leaves AirPlay
/// on with no PIN gets `fresh_pin` in the same write (module doc).
async fn make_airplay_pin(
    pool: &SqlitePool,
    writes: &mut Vec<(String, String)>,
    fresh_pin: impl FnOnce() -> String,
) {
    use sp_core::screen_share_airplay::{
        self as cfg, SETTING_AIRPLAY_ENABLED, SETTING_AIRPLAY_PIN,
    };
    let sent = |key: &str| {
        writes
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    };
    let (enabled_sent, pin_sent) = (sent(SETTING_AIRPLAY_ENABLED), sent(SETTING_AIRPLAY_PIN));
    if enabled_sent.is_none() && pin_sent.is_none() {
        return;
    }
    let stored = |key: &'static str| async move {
        crate::db::models::get_setting(pool, key)
            .await
            .ok()
            .flatten()
    };
    let enabled = match enabled_sent {
        Some(v) => Some(v),
        None => stored(SETTING_AIRPLAY_ENABLED).await,
    };
    let pin = match pin_sent {
        Some(v) => Some(v),
        None => stored(SETTING_AIRPLAY_PIN).await,
    };
    if !cfg::enabled(enabled.as_deref()) || cfg::pin(pin.as_deref()).is_some() {
        return;
    }
    let made = fresh_pin();
    writes.retain(|(k, _)| k != SETTING_AIRPLAY_PIN);
    writes.push((SETTING_AIRPLAY_PIN.to_string(), made));
}

// ---------------------------------------------------------------------------
// Settings endpoints
// ---------------------------------------------------------------------------

pub async fn get_settings(State(state): State<AppState>) -> impl IntoResponse {
    let rows = sqlx::query("SELECT key, value FROM settings ORDER BY key")
        .fetch_all(&state.pool)
        .await;

    match rows {
        Ok(rows) => {
            let mut map = serde_json::Map::new();
            for r in &rows {
                let key: String = r.get("key");
                let value: String = r.get("value");
                let value = shown(&key, value);
                map.insert(key, serde_json::Value::String(value));
            }
            Json(serde_json::Value::Object(map)).into_response()
        }
        Err(e) => {
            warn!("get_settings error: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

pub async fn update_settings(
    State(state): State<AppState>,
    Json(body): Json<UpdateSettingsRequest>,
) -> impl IntoResponse {
    let writes = match prepare(&state.pool, &body.settings).await {
        Ok(writes) => writes,
        Err(reason) => {
            warn!("settings PATCH refused: {reason}");
            return (StatusCode::BAD_REQUEST, reason).into_response();
        }
    };
    let held = crate::playback::playlist_fx::WRITES.lock().await;
    match store(&state.pool, &writes, &held).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => {
            warn!("update_settings: {why} — nothing stored");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// Store [`prepare`]d writes: all of them or none (#364 round 6), with what a
/// change sets off. `_held` is the settings' write lock
/// (`playlist_fx::WRITES`, #358: a switch into the PP profile loads PP's copy
/// afresh and no playlist sound's PUT lands between the two); a caller that
/// reads before it writes (#405) takes it before the read.
pub async fn store(
    pool: &SqlitePool,
    writes: &[(String, String)],
    _held: &tokio::sync::MutexGuard<'_, ()>,
) -> Result<(), String> {
    use crate::playback::playlist_fx_profile::{enters_pp, read_profile, switch_loads};
    // The edits go BEFORE the setting is stored: a failed drop leaves the
    // profile where it was, so the next PATCH loads again.
    if enters_pp(read_profile(pool).await, writes) {
        switch_loads(pool)
            .await
            .map_err(|e| format!("loading PP's playlist sound failed: {e}"))?;
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| format!("starting the write failed: {e}"))?;
    for (key, value) in writes {
        crate::db::models::set_setting(&mut *tx, key, value)
            .await
            .map_err(|e| format!("writing {key} failed: {e}"))?;
    }
    tx.commit()
        .await
        .map_err(|e| format!("storing the settings failed: {e}"))?;
    // #389 review: the push's body carries this gain, so PP pushes again (a
    // node that pushes nowhere ignores it).
    use sp_core::presentation_gain::SETTING_PRESENTATION_GAIN_DB;
    if writes
        .iter()
        .any(|(k, _)| k == SETTING_PRESENTATION_GAIN_DB)
    {
        crate::peer::playlist_fx_push::changed();
    }
    Ok(())
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "settings_tests_audio.rs"]
mod tests_audio;
#[cfg(test)]
#[path = "settings_tests_gain.rs"]
mod tests_gain;
#[cfg(test)]
#[path = "settings_tests_web_tls.rs"]
mod tests_web_tls;
