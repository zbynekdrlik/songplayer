//! The decode cap of a song (#282) and what the GPU decode did (#223 S3b,
//! #279).
//!
//! - Every song opens GPU-resident on its pipeline's producer
//!   (`gpu_resident::PipelineGpu`), in software when it gets none, or (an
//!   item whose picture fades) when its pictures must lie in RAM. There is
//!   no setting for it (#279 P5).
//! - The decode cap ([`DecodeCap`]) is `max_resolution` through the
//!   download's own rule (`downloader::format::max_resolution`: automatic =
//!   2160). It is applied before any pipeline opens a song ([`start`], from
//!   `lib.rs`), then every [`VIDEO_DECODE_SETTINGS_POLL`] by
//!   [`run_settings_task`]; the paced decode producer opens each song at
//!   it, so a picture larger than the cap's 16:9 box is scaled at decode
//!   (`sp_decoder::hw_decode::scaled_size`), and a change applies from the
//!   next song.
//! - `GET /api/v1/status` → `video_decode` ([`status`]): the cap, the
//!   process's `sp_decoder::hw_counters` (every reader opened GPU-resident,
//!   the decode bench's included; the scaled opens of any mode), the VRAM
//!   refusals, the pipelines that decode on the GPU with their rings and
//!   the stuck readers (#319).
//!
//! The reader decides the rest (`sp_decoder::hw_decode`): a GPU open that
//! fails, or a decode error on the GPU path, falls back to software for
//! that file with a WARN — never a dead song.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sp_core::config::{DEFAULT_MAX_RESOLUTION, SETTING_MAX_RESOLUTION};
use sp_decoder::{DetachedCounts, HwDecodeStats};
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use tracing::{info, warn};

use crate::downloader::format::max_resolution;
use crate::playback::gpu_resident::{PipelineDecode, pipelines};

/// How often the settings task re-reads `max_resolution` (the cadence of
/// the other settings tasks: MAX, VBAN).
pub const VIDEO_DECODE_SETTINGS_POLL: Duration = Duration::from_secs(5);

/// #282: the process's decode cap (rows; `max_resolution`'s rule), as last
/// applied.
#[derive(Debug)]
pub struct DecodeCap(AtomicU32);

impl Default for DecodeCap {
    fn default() -> Self {
        DecodeCap(AtomicU32::new(DEFAULT_MAX_RESOLUTION))
    }
}

impl DecodeCap {
    /// The cap a song opened now is decoded under (rows: a picture larger
    /// than its 16:9 box is scaled into it).
    pub fn max_height(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }

    /// Apply the cap `rows`; whether it changed.
    pub fn set_max_height(&self, rows: u32) -> bool {
        self.0.swap(rows, Ordering::Relaxed) != rows
    }
}

static GLOBAL: OnceLock<Arc<DecodeCap>> = OnceLock::new();

/// The process's cap (the paced producer reads it at each song's open).
pub fn global() -> Arc<DecodeCap> {
    GLOBAL.get_or_init(Arc::default).clone()
}

/// The cap from the stored `max_resolution`: the download's own rule.
pub async fn load_max_height(pool: &SqlitePool) -> Result<u32, sqlx::Error> {
    let raw = crate::db::models::get_setting(pool, SETTING_MAX_RESOLUTION).await?;
    Ok(max_resolution(raw.as_deref()))
}

/// Apply the stored cap to `cap`; whether it changed. An unreadable setting
/// changes nothing.
pub async fn apply_setting(pool: &SqlitePool, cap: &DecodeCap) -> bool {
    match load_max_height(pool).await {
        Ok(rows) => {
            let changed = cap.set_max_height(rows);
            if changed {
                info!(
                    max_height = rows,
                    "video decode: the cap applied (from the next song)"
                );
            }
            changed
        }
        Err(e) => {
            warn!(%e, "video decode: reading the settings failed");
            false
        }
    }
}

/// Re-read the settings every `poll` and apply a change, until shutdown.
pub async fn run_settings_task(
    pool: SqlitePool,
    cap: Arc<DecodeCap>,
    mut shutdown: broadcast::Receiver<()>,
    poll: Duration,
) {
    loop {
        tokio::select! {
            _ = shutdown.recv() => break,
            _ = tokio::time::sleep(poll) => {
                apply_setting(&pool, &cap).await;
            }
        }
    }
    info!("video decode: settings task stopped");
}

/// Apply the stored cap to the process value BEFORE any pipeline opens a
/// song, then start its settings task (`lib.rs`, before the pipelines).
pub async fn start(pool: &SqlitePool, shutdown: &broadcast::Sender<()>) {
    let cap = global();
    apply_setting(pool, &cap).await;
    info!(
        max_height = cap.max_height(),
        "video decode: the cap at startup"
    );
    tokio::spawn(run_settings_task(
        pool.clone(),
        cap,
        shutdown.subscribe(),
        VIDEO_DECODE_SETTINGS_POLL,
    ));
}

/// `GET /api/v1/status` → `video_decode`. Every count runs since the process
/// started (files, not live state). A missing key deserializes to its zero
/// value (older clients / the mock stay ok).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoDecodeStatus {
    /// Opens asked for on the GPU path (a file that then opened nowhere
    /// counts here and in none of the counts below).
    pub hw_requested: u64,
    /// Of those, the ones whose first picture came out of the GPU decoder
    /// (#282: a file opened scaled to the cap counts in neither this nor
    /// `mf_software`; its decoder is not visible behind the video
    /// processor).
    pub gpu_decodes: u64,
    /// Of those, the ones on the GPU path that Media Foundation's decoder
    /// decoded in software (no decoder on the GPU for the stream).
    pub mf_software: u64,
    /// Of those, the ones whose open there failed (decoded in software).
    pub open_fallbacks: u64,
    /// Reopens in software after a decode error on the GPU path.
    pub mid_stream_fallbacks: u64,
    /// Changes of decode path mid-file on the GPU path with no error (Media
    /// Foundation's decoder changed its mind).
    pub path_changes: u64,
    /// The last fall back: `"open: …"` / `"mid-stream: …"`.
    pub last_fallback: Option<String>,
    /// #282: the decode cap in force (rows; `max_resolution`'s rule): a
    /// picture larger than its 16:9 box opens scaled into it.
    pub max_height: u32,
    /// #282: files opened scaled to the cap (any mode).
    pub scaled_opens: u64,
    /// #282: scaled opens Media Foundation refused (those files played at
    /// their own size).
    pub scale_refusals: u64,
    /// #279 P3a: of `hw_requested`, the GPU-resident opens on the D3D path.
    pub gpu_resident_opens: u64,
    /// #279 P4: songs that decoded in software because the card had no memory
    /// left for them.
    pub vram_refusals: u64,
    /// #279 P3a: the pipelines that decode on the GPU or hold a producer,
    /// each with its ring.
    pub pipelines: Vec<PipelineDecode>,
    /// #319: video readers whose thread was still inside a read
    /// `sp_decoder::DETACH_WARN_AFTER` (10 s) after their song dropped them
    /// (a hung read; one WARN each, naming the file).
    pub stuck_video_readers: u64,
    /// #319: of those, the ones whose read has not returned yet: each still
    /// holds its file and, GPU-resident, one ring slot.
    pub stuck_video_readers_now: u64,
}

/// The status of `cap`, `stats`, `pipelines` and the stuck video
/// readers (#319).
pub fn status_of(
    cap: &DecodeCap,
    stats: HwDecodeStats,
    pipelines: Vec<PipelineDecode>,
    vram_refusals: u64,
    readers: DetachedCounts,
) -> VideoDecodeStatus {
    VideoDecodeStatus {
        hw_requested: stats.requested,
        gpu_decodes: stats.gpu_decodes,
        mf_software: stats.mf_software,
        open_fallbacks: stats.open_fallbacks,
        mid_stream_fallbacks: stats.mid_stream_fallbacks,
        path_changes: stats.path_changes,
        last_fallback: stats.last_fallback,
        max_height: cap.max_height(),
        scaled_opens: stats.scaled_opens,
        scale_refusals: stats.scale_refusals,
        gpu_resident_opens: stats.resident_opens,
        vram_refusals,
        pipelines,
        stuck_video_readers: readers.stuck,
        stuck_video_readers_now: readers.stuck_now,
    }
}

/// The process's status (the global cap, `sp_decoder::hw_counters`,
/// the GPU-resident pipelines' table and `sp_decoder::detached_readers`).
pub fn status() -> VideoDecodeStatus {
    status_of(
        &global(),
        sp_decoder::hw_counters().snapshot(),
        pipelines().status(),
        pipelines().vram_refusals(),
        sp_decoder::detached_readers().snapshot(),
    )
}

#[cfg(test)]
#[path = "video_decode_tests.rs"]
mod tests;
