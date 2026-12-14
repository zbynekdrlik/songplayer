//! #355: PP pushes its playlists' sound (volume + EQ, #242) to SNV.
//!
//! The owner's ruling (28.11.2026): at a joint event SNV plays with PP's
//! per-playlist sound. SNV lists no peer (it asks nobody), so SNV never
//! fetches it: the node whose `peers` lists `snv` (PP) PUTs every one of
//! its playlists (`{youtube_playlist_id, name, audio_gain_db, audio_eq}`,
//! the kind-`test` playlist left out) to SNV's
//! `PUT /api/v1/peer/playlist-fx` (`peer::playlist_fx_receive`), with its
//! peer key and Cloudflare token, like a catalog read.
//!
//! When ([`run`]): [`FIRST_AFTER`] after the start, once the edits here
//! went quiet for [`DEBOUNCE`] after an accepted
//! `PUT /api/v1/playlists/{id}/audio` ([`changed`]; a drag that never stops
//! still pushes every [`MAX_DEBOUNCE`]), and every [`EVERY`]; a failed push
//! again after [`RETRY`]. A node that lists no `snv` peer (SNV itself)
//! sends nothing. SNV answers 503 while the operator paused its transfers (its
//! background hold #230 lets this push through): the push waits SNV's `Retry-After` (600 s
//! = [`EVERY`]), and SNV keeps the copy it last stored.
//!
//! The last push is on `/api/v1/status.audio_fx_profile.push` ([`last`]).

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use sp_core::audio_fx_profile::{FxPushStatus, youtube_playlist_id};
use sqlx::SqlitePool;
use tokio::sync::{Notify, broadcast};
use tracing::{debug, info, warn};

use super::Exchange;
use super::config::NodeConfig;
use super::playlist_fx_wire::{PATH, PushAnswer, PushBody, PushedPlaylist};
use crate::db::models_playlist_fx::row_fx;

/// The peer the set goes to.
pub const PEER: &str = "snv";
/// The first push after the start.
pub const FIRST_AFTER: Duration = Duration::from_secs(30);
/// A push after an edit here waits until the edits went quiet this long.
pub const DEBOUNCE: Duration = Duration::from_secs(2);
/// ... but never longer than this after the first edit.
pub const MAX_DEBOUNCE: Duration = Duration::from_secs(10);
/// The regular push.
pub const EVERY: Duration = Duration::from_secs(600);
/// A failed push is tried again after this.
pub const RETRY: Duration = Duration::from_secs(60);
/// The largest answer read.
pub const MAX_ANSWER_BYTES: usize = 64 << 10;

/// The edits' wake-up [`changed`] rings (`lib.rs` hands it to [`run`]).
pub fn wake() -> &'static Notify {
    static WAKE: OnceLock<Notify> = OnceLock::new();
    WAKE.get_or_init(Notify::new)
}

fn store() -> &'static Mutex<Option<FxPushStatus>> {
    static LAST: Mutex<Option<FxPushStatus>> = Mutex::new(None);
    &LAST
}

/// A playlist's sound (or the global presentation gain, #389) changed
/// here: push again soon (a node that pushes nowhere ignores it).
pub fn changed() {
    #[cfg(test)]
    CHANGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    wake().notify_one();
}

/// The [`changed`] calls in this process (tests: every test sees them all,
/// so a test reads only that the count grew).
#[cfg(test)]
static CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
pub(crate) fn changes() -> u64 {
    CHANGES.load(std::sync::atomic::Ordering::Relaxed)
}

/// The last push [`run`] made, if any.
pub fn last() -> Option<FxPushStatus> {
    store().lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// This node's playlists as they are pushed (the kind-`test` one left out),
/// by id. A stored sound that does not read is pushed as the default.
/// Each its OWN sound: the global presentation gain travels once, in the
/// body (#389 review, [`push_once`]).
pub async fn pushed_playlists(pool: &SqlitePool) -> Result<Vec<PushedPlaylist>, sqlx::Error> {
    type Row = (i64, String, String, f64, String, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, youtube_url, audio_gain_db, audio_eq, kind FROM playlists \
         WHERE kind IS NOT 'test' ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    let global = crate::playback::playlist_fx_profile::read_presentation_gain(pool).await;
    Ok(rows
        .into_iter()
        .map(|(id, name, url, gain, eq, kind)| {
            let fx = row_fx(id, gain, &eq);
            let fx = if kind.as_deref() == Some(crate::presentation::PRESENTATION_KIND) {
                sp_core::presentation_gain::with_global(fx, global)
            } else {
                fx
            };
            PushedPlaylist {
                youtube_playlist_id: youtube_playlist_id(&url),
                name,
                audio_gain_db: fx.gain_db,
                audio_eq: fx.eq,
            }
        })
        .collect())
}

/// What one push did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// This node lists no `snv` peer (or its settings do not hold): nothing sent.
    NotConfigured,
    Sent(FxPushStatus),
}

/// Push this node's set to its peer `snv` now.
pub async fn push_once(ex: &Exchange) -> Outcome {
    let cfg = match NodeConfig::load(&ex.pool).await {
        Ok(cfg) => cfg,
        Err(e) => {
            debug!(error = %e, "playlist sound push: the exchange settings do not hold");
            return Outcome::NotConfigured;
        }
    };
    let (Some(node), Some(peer)) = (cfg.node_name.as_deref(), cfg.peer(PEER)) else {
        return Outcome::NotConfigured;
    };
    let mut status = FxPushStatus {
        peer: PEER.to_string(),
        at_ms: super::wire::now_ms(),
        ..Default::default()
    };
    let playlists = match pushed_playlists(&ex.pool).await {
        Ok(p) => p,
        Err(e) => {
            status.error = Some(format!("local: reading the playlists failed: {e}"));
            return Outcome::Sent(status);
        }
    };
    status.sent = playlists.len();
    let body = match serde_json::to_vec(&PushBody {
        node,
        // #389 review: SNV plays PP's presentations with PP's gain.
        presentation_gain_db: crate::playback::playlist_fx_profile::read_presentation_gain(
            &ex.pool,
        )
        .await,
        playlists: &playlists,
    }) {
        Ok(b) => b,
        Err(e) => {
            status.error = Some(format!("local: {e}"));
            return Outcome::Sent(status);
        }
    };
    let answer = ex.client.put_json(peer, PATH, body, MAX_ANSWER_BYTES).await;
    match answer.map(|bytes| serde_json::from_slice::<PushAnswer>(&bytes)) {
        Ok(Ok(a)) => {
            status.ok = true;
            status.matched = a.matched;
            status.unmatched = a.unmatched;
        }
        Ok(Err(e)) => {
            status.error = Some(format!(
                "bad answer: line {} column {}",
                e.line(),
                e.column()
            ));
        }
        Err(e) => {
            status.paused = e == super::client::PeerError::Paused;
            status.error = Some(e.to_string());
        }
    }
    Outcome::Sent(status)
}

/// Whether a push says something the one before did not (INFO, else DEBUG).
pub fn news(before: Option<&FxPushStatus>, now: &FxPushStatus) -> bool {
    before.is_none_or(|b| {
        (b.ok, b.matched, &b.unmatched, &b.error, b.sent)
            != (now.ok, now.matched, &now.unmatched, &now.error, now.sent)
    })
}

/// When the next push is due after `outcome`: a failure soon, a paused
/// SNV after its `Retry-After` (600 s), else the regular push.
pub fn next_after(outcome: &Outcome) -> Duration {
    match outcome {
        Outcome::Sent(s) if !s.ok && !s.paused => RETRY,
        _ => EVERY,
    }
}

/// How a push is logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    /// A new failure.
    Warn,
    /// A push taken that says something new.
    Info,
    /// As before (DEBUG).
    Quiet,
}

/// How `now` is logged after `before`: once per change, never per push.
pub fn log_kind(before: Option<&FxPushStatus>, now: &FxPushStatus) -> LogKind {
    match (now.ok, news(before, now)) {
        (false, true) => LogKind::Warn,
        (true, true) => LogKind::Info,
        _ => LogKind::Quiet,
    }
}

/// Wait for the next push: `wait` passes, or an edit here (`wake`) and then
/// [`DEBOUNCE`] of quiet (at most [`MAX_DEBOUNCE`]); `false` on shutdown.
async fn next_push(wait: Duration, wake: &Notify, shutdown: &mut broadcast::Receiver<()>) -> bool {
    tokio::select! {
        _ = shutdown.recv() => return false,
        _ = tokio::time::sleep(wait) => return true,
        _ = wake.notified() => {}
    }
    let deadline = tokio::time::Instant::now() + MAX_DEBOUNCE;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let quiet = tokio::time::sleep(DEBOUNCE.min(left));
        tokio::select! {
            _ = shutdown.recv() => return false,
            _ = quiet => return true,
            _ = wake.notified() => {}
        }
    }
}

/// Push `first_after` the start (production: [`FIRST_AFTER`]), after the
/// edits `wake` rings ([`wake`]) and every [`EVERY`], until shutdown.
pub async fn run(
    ex: std::sync::Arc<Exchange>,
    mut shutdown: broadcast::Receiver<()>,
    first_after: Duration,
    wake: &'static Notify,
) {
    let mut wait = first_after;
    while next_push(wait, wake, &mut shutdown).await {
        let outcome = push_once(&ex).await;
        wait = next_after(&outcome);
        let Outcome::Sent(status) = outcome else {
            continue;
        };
        let (peer, sent) = (PEER, status.sent);
        match log_kind(last().as_ref(), &status) {
            LogKind::Warn => warn!(peer, sent, error = ?status.error, paused = status.paused,
                "playlist sound push: not taken - trying again later"),
            LogKind::Info => info!(peer, sent, matched = status.matched,
                unmatched = ?status.unmatched, "playlist sound push: taken"),
            LogKind::Quiet => debug!(peer, ok = status.ok, error = ?status.error,
                "playlist sound push: as before"),
        }
        *store().lock().unwrap_or_else(|p| p.into_inner()) = Some(status);
    }
}

#[cfg(test)]
#[path = "playlist_fx_push_tests.rs"]
mod tests;
