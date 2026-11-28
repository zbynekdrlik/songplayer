//! #229: the node exchange. Every SongPlayer node (SNV, PP) serves what it has
//! processed and asks its peers before a heavy job, so no node redoes what
//! another already did (`.claude/rules/peer-exchange.md`, spec
//! `docs/superpowers/specs/2026-10-06-pp-site-node-exchange-design.md`).

pub mod api;
pub mod ask;
pub mod audio;
pub mod board;
pub mod catalog;
pub mod client;
pub mod config;
pub mod decide;
pub mod download;
pub mod fetch;
pub mod follow;
pub mod follow_title;
pub mod hash;
pub mod hasher;
pub mod kind;
pub mod lan;
pub mod leftovers; // #261: the records of a video no row has any more go, daily
pub mod lyrics;
pub mod playlist_fx_push; // #355: PP pushes its playlists' sound to SNV
pub mod playlist_fx_receive; // #355: SNV stores PP's set as profile `pp`
pub mod playlist_fx_wire; // #355: the push's body, parsed strictly
pub mod queued;
pub mod repair;
pub mod song_swap; // #304: a held job takes the peer's song first
pub mod standin;
pub mod stems;
pub mod throttle;
pub mod transfer_probe;
pub mod wire;

pub use ask::{Ask, FetchPlan, PeerStep};

use std::path::PathBuf;
use std::sync::Arc;

use sp_core::config::SETTING_PEER_TRANSFERS_PAUSED;
use sqlx::SqlitePool;
use tracing::warn;

/// This node in the exchange: its database, its cache dir, its job board and
/// its peer client. One per process, built by `lib.rs`.
pub struct Exchange {
    /// The node's database: the exchange settings are read from it live.
    pub pool: SqlitePool,
    /// The node's cache dir, where its processed files live: the catalog
    /// names `{yt}_lyrics.json` in it.
    pub cache_dir: PathBuf,
    /// The jobs this node runs, each announced while the worker hook that
    /// runs it holds its guard (`Exchange::ask`); the catalog lists them.
    pub board: Arc<board::JobBoard>,
    /// Reads the peers' catalogs and fetches their artifacts.
    pub(crate) client: client::PeerClient,
    /// Held while a transfer probe runs (`transfer_probe`): one at a time.
    pub(crate) transfer_probe: tokio::sync::Mutex<()>,
    /// #264: the lyrics follow's memory and status (`follow`).
    pub(crate) follow: std::sync::Mutex<follow::FollowState>,
    /// #269: the title follow's memory and status (`follow_title`).
    pub(crate) title_follow: std::sync::Mutex<follow::FollowState<follow_title::TitleWhy>>,
    /// #355: the live register of the playlists' sound a push from PP
    /// updates (the process-wide one; a test node's own).
    pub(crate) fx: &'static crate::playback::playlist_fx::FxRegister,
}

impl Exchange {
    pub fn new(pool: SqlitePool, cache_dir: PathBuf) -> Arc<Self> {
        Self::with_fx(pool, cache_dir, crate::playback::playlist_fx::global())
    }

    /// [`Self::new`] with its own playlist-sound register (#355).
    pub(crate) fn with_fx(
        pool: SqlitePool,
        cache_dir: PathBuf,
        fx: &'static crate::playback::playlist_fx::FxRegister,
    ) -> Arc<Self> {
        Arc::new(Self {
            pool,
            cache_dir,
            board: Arc::new(board::JobBoard::default()),
            client: client::PeerClient::new(),
            transfer_probe: tokio::sync::Mutex::new(()),
            follow: std::sync::Mutex::new(follow::FollowState::default()),
            title_follow: std::sync::Mutex::new(follow::FollowState::default()),
            fx,
        })
    }

    /// Announce `job` for `youtube_id` on this node's job board while the
    /// guard lives.
    pub fn announce(&self, youtube_id: &str, job: kind::Job) -> board::JobGuard {
        self.board.announce(youtube_id, job)
    }

    /// No new transfer either way, no hashing: [`Self::pause_reason`] names
    /// one.
    pub(crate) async fn transfers_paused(&self) -> bool {
        self.pause_reason().await.is_some()
    }

    /// Why transfers wait now: the operator's `peer_transfers_paused`
    /// ([`PAUSED_BY_OPERATOR`]) or #230's background hold
    /// ([`PAUSED_BY_HOLD`]); `None` while they run.
    pub(crate) async fn pause_reason(&self) -> Option<&'static str> {
        if self.operator_paused().await {
            return Some(PAUSED_BY_OPERATOR);
        }
        let held = crate::background_hold::holds(&self.pool, crate::background_hold::Job::Peer);
        held.await.then_some(PAUSED_BY_HOLD)
    }

    /// `peer_transfers_paused` = "true" (the operator's own pause). A failed
    /// read is WARNed and reads as not paused.
    pub(crate) async fn operator_paused(&self) -> bool {
        let raw = crate::db::models::get_setting(&self.pool, SETTING_PEER_TRANSFERS_PAUSED)
            .await
            .inspect_err(|e| warn!("exchange: reading {SETTING_PEER_TRANSFERS_PAUSED} failed: {e}"))
            .ok()
            .flatten();
        sp_core::config::peer_transfers_paused(raw.as_deref())
    }
}

/// The pause reasons (the peer API's 503 names one in `x-sp-paused`).
pub const PAUSED_BY_OPERATOR: &str = "operator";
pub const PAUSED_BY_HOLD: &str = "background-hold";

/// Every route of the exchange: the LAN status (no key) and the peer API
/// (`X-SP-Peer-Key`); `lib.rs` merges it into the app's router.
pub fn router(ex: Arc<Exchange>) -> axum::Router {
    lan::router(ex.clone()).merge(api::router(ex))
}

#[cfg(test)]
pub(crate) mod rig;
