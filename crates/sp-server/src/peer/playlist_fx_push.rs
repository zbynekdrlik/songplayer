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
//! When ([`run`]): [`FIRST_AFTER`] after the start, [`DEBOUNCE`] after an
//! accepted `PUT /api/v1/playlists/{id}/audio` here ([`changed`]), and
//! every [`EVERY`]; a failed push again after [`RETRY`]. A node that lists
//! no `snv` peer (SNV itself) sends nothing. SNV answers 503 while its
//! transfers are paused or its background hold runs (#230): the push is
//! retried, and SNV keeps the copy it last stored.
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
/// A push after an edit here waits this long for the next edit.
pub const DEBOUNCE: Duration = Duration::from_secs(2);
/// The regular push.
pub const EVERY: Duration = Duration::from_secs(600);
/// A failed push is tried again after this.
pub const RETRY: Duration = Duration::from_secs(60);
/// The largest answer read.
pub const MAX_ANSWER_BYTES: usize = 64 << 10;

fn wake() -> &'static Notify {
    static WAKE: OnceLock<Notify> = OnceLock::new();
    WAKE.get_or_init(Notify::new)
}

fn store() -> &'static Mutex<Option<FxPushStatus>> {
    static LAST: Mutex<Option<FxPushStatus>> = Mutex::new(None);
    &LAST
}

/// A playlist's sound changed here: push again soon (a node that pushes
/// nowhere ignores it).
pub fn changed() {
    wake().notify_one();
}

/// The last push [`run`] made, if any.
pub fn last() -> Option<FxPushStatus> {
    store().lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// This node's playlists as they are pushed (the kind-`test` one left out),
/// by id. A stored sound that does not read is pushed as the default.
pub async fn pushed_playlists(pool: &SqlitePool) -> Result<Vec<PushedPlaylist>, sqlx::Error> {
    let rows: Vec<(i64, String, String, f64, String)> = sqlx::query_as(
        "SELECT id, name, youtube_url, audio_gain_db, audio_eq FROM playlists \
         WHERE kind IS NOT 'test' ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, url, gain, eq)| {
            let fx = row_fx(id, gain, &eq);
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
        Err(e) => status.error = Some(e.to_string()),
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

/// When the next push is due after `outcome`.
pub fn next_after(outcome: &Outcome) -> Duration {
    match outcome {
        Outcome::Sent(s) if !s.ok => RETRY,
        _ => EVERY,
    }
}

/// Push at the start, after each change here and every [`EVERY`], until shutdown.
pub async fn run(ex: std::sync::Arc<Exchange>, mut shutdown: broadcast::Receiver<()>) {
    let mut wait = FIRST_AFTER;
    loop {
        tokio::select! {
            _ = shutdown.recv() => return,
            _ = tokio::time::sleep(wait) => {}
            _ = wake().notified() => {
                tokio::select! {
                    _ = shutdown.recv() => return,
                    _ = tokio::time::sleep(DEBOUNCE) => {}
                }
            }
        }
        let outcome = push_once(&ex).await;
        wait = next_after(&outcome);
        let Outcome::Sent(status) = outcome else {
            continue;
        };
        let before = last();
        if !status.ok && news(before.as_ref(), &status) {
            warn!(peer = PEER, error = ?status.error, sent = status.sent,
                "playlist sound push: not taken - trying again in a minute");
        } else if status.ok && news(before.as_ref(), &status) {
            info!(peer = PEER, sent = status.sent, matched = status.matched,
                unmatched = ?status.unmatched, "playlist sound push: taken");
        } else {
            debug!(peer = PEER, ok = status.ok, error = ?status.error, "playlist sound push: as before");
        }
        *store().lock().unwrap_or_else(|p| p.into_inner()) = Some(status);
    }
}

#[cfg(test)]
#[path = "playlist_fx_push_tests.rs"]
mod tests;
