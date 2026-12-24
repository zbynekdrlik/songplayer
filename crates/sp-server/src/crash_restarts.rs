//! #414: the app's unplanned ends, as the keeper (`crates/sp-keeper`) left
//! them in `crash-restarts.json`: told in the log and the audio fault ledger
//! at the next start, and answered to the dashboard.

use std::path::{Path, PathBuf};

use axum::Json;
use axum::extract::State;
use sp_core::crash_restarts::{CrashEnd, CrashRestarts, SHOWN_MS, code_text};
use sqlx::SqlitePool;
use tracing::{info, warn};

use crate::audio_faults::model::{FaultRow, Severity, kinds};
use crate::audio_faults::{RETENTION_MS, store, utc_now_ms};

/// The app's path in the ledger: every output was silent.
const PATH: &str = "app";

/// Tells the ends that came since the last start.
pub async fn tell(pool: &SqlitePool, data_dir: &Path) {
    let file = sp_keeper::record::path_in(data_dir);
    let ends = match sp_keeper::record::read(&file) {
        Ok(ends) => ends,
        Err(e) => return warn!(%e, "the record of crashes could not be read"),
    };
    match record(pool, &ends, utc_now_ms()).await {
        Ok(0) => {}
        Ok(crashes) => info!(crashes, "audio faults: the app's crashes recorded"),
        Err(e) => warn!(%e, "audio faults: the app's crashes could not be recorded"),
    }
}

/// Writes every end the ledger does not hold yet; how many.
async fn record(pool: &SqlitePool, ends: &[CrashEnd], now_ms: i64) -> Result<usize, sqlx::Error> {
    let told: Option<i64> =
        sqlx::query_scalar("SELECT MAX(ts_ms) FROM audio_faults WHERE path = ?")
            .bind(PATH)
            .fetch_one(pool)
            .await?;
    let from_ms = told.unwrap_or(now_ms - RETENTION_MS);
    let rows: Vec<FaultRow> = ends
        .iter()
        .filter(|end| end.at_ms > from_ms)
        .map(row)
        .collect();
    store::insert(pool, &rows).await?;
    Ok(rows.len())
}

/// The ledger's row of `end`, and its line in the log.
fn row(end: &CrashEnd) -> FaultRow {
    warn!(
        exit_code = end.exit_code.map(code_text),
        ended_at_utc_ms = end.at_ms,
        ran_s = end.ran_s,
        crashes_in_a_row = end.streak,
        restart_in_s = end.restart_in_s,
        "the app ended unplanned"
    );
    FaultRow {
        ts_ms: end.at_ms,
        path: PATH.to_string(),
        kind: kinds::CRASH,
        severity: Severity::Loss,
        // No code: -1, which is shown as none.
        amount: end.exit_code.map_or(-1, i64::from),
        detail: "Aplikácia MediaPlayer".to_string(),
    }
}

/// When the last end came, UTC ms.
pub fn last_ms(data_dir: &Path) -> Option<i64> {
    let ends = sp_keeper::record::read(&sp_keeper::record::path_in(data_dir)).ok()?;
    ends.last().map(|end| end.at_ms)
}

/// `GET /api/v1/crash-restarts`.
pub async fn get(State(state): State<crate::AppState>) -> Json<CrashRestarts> {
    // The media cache is a folder of the data folder (`src-tauri`'s start).
    let data_dir = state
        .cache_dir
        .parent()
        .map_or(PathBuf::new(), PathBuf::from);
    let args: Vec<String> = std::env::args().collect();
    let unrecorded = sp_keeper::args::unrecorded(&args);
    Json(answer(
        &data_dir,
        sp_keeper::kept(),
        unrecorded,
        utc_now_ms(),
    ))
}

/// `unrecorded` = the keeper could not write a crash of this app's row.
fn answer(data_dir: &Path, kept: Option<bool>, unrecorded: bool, now_ms: i64) -> CrashRestarts {
    let file = sp_keeper::record::path_in(data_dir);
    let mut error =
        unrecorded.then(|| "the keeper could not record a crash, see sp-keeper.log".to_string());
    let mut ends = sp_keeper::record::read(&file).unwrap_or_else(|e| {
        warn!(%e, "the record of crashes could not be read");
        error = Some(format!("{}: {e}", file.display()));
        Vec::new()
    });
    ends.retain(|end| now_ms - end.at_ms < SHOWN_MS);
    CrashRestarts {
        kept,
        ends,
        now_ms,
        error,
    }
}

#[cfg(test)]
#[path = "crash_restarts_tests.rs"]
mod tests;
