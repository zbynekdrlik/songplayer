//! #415: the page host, the contained browser (`sp-web-host.exe`, CEF) that
//! shows a presentation's web pages off-screen, as SongPlayer drives it.
//!
//! - [`pages`]: which pages are loaded and what each one is doing (pure);
//! - [`client`]: the task that starts the host, talks to it and starts it
//!   again;
//! - `proxy`: the pages' only way to the network, never to this PC;
//! - [`feed`]: a page's pictures and sound, for the pipeline;
//! - [`files`]: what a person gives a page;
//! - [`sign_out`]: the end of all logins;
//! - [`stored`]: what is read from the store;
//! - [`launch`]: where the host's files are; `client_win`: the contained start.
//!
//! - [`picture`]: a page's newest picture as NV12; [`view`]: as a JPEG for the
//!   operator's browser.
//!
//! The presentation's pipeline plays a page like its other items
//! (`playback::media`, `playback::page_producer`).

pub mod client;
#[cfg(windows)]
pub mod client_win;
pub mod feed;
pub mod files;
pub mod launch;
pub mod pages;
pub mod picture;
#[cfg(windows)]
mod picture_win;
mod proxy;
pub mod sign_out;
pub mod stored;
pub mod view;

use std::path::PathBuf;
use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::broadcast;
use tracing::{info, warn};

pub use client::WebHost;
use feed::Feed;
use pages::{Full, Why};

/// Whether this server can show a web page. The dashboard offers "Webová
/// stránka" only when it can, and a page's item is `ready` then.
pub fn available() -> bool {
    #[cfg(test)]
    return tests::SHOWS_PAGES.get();
    #[cfg(not(test))]
    cfg!(windows)
}

/// Why a page did not go live.
#[derive(Debug, thiserror::Error)]
pub enum LiveError {
    #[error("{}", .0.text())]
    Full(Full),
    #[error("the store: {0}")]
    Store(#[from] sqlx::Error),
    #[error("the item is no web page")]
    NoPage,
}

impl WebHost {
    /// Item `item` of presentation `id`, a web page, goes to the program: load
    /// it (or use it on) and load the next page after it ahead. For any other
    /// item: [`Self::item_live`].
    pub async fn page_live(
        &self,
        pool: &SqlitePool,
        id: i64,
        item: i64,
    ) -> Result<Arc<Feed>, LiveError> {
        let found = stored::of_item(pool, id, item).await?;
        let (page, settings) = found.ok_or(LiveError::NoPage)?;
        let feed = self
            .load(page, &settings, Why::Live(id))
            .map_err(LiveError::Full)?;
        self.ahead(pool, id, item).await;
        Ok(feed)
    }

    /// An item that is no page goes to the program: the page that was there
    /// is live no more, the next one is loaded ahead.
    pub async fn item_live(&self, pool: &SqlitePool, id: i64, item: i64) {
        self.leave_program(id);
        self.ahead(pool, id, item).await;
    }

    /// A help, never a condition: without it the page loads when it is tapped.
    async fn ahead(&self, pool: &SqlitePool, id: i64, item: i64) {
        match stored::after(pool, id, item).await {
            Ok(Some((page, settings))) => {
                if self.load(page, &settings, Why::Ahead).is_err() {
                    info!(page, "web host: no room to load the next page ahead");
                }
            }
            Ok(None) => {}
            Err(e) => warn!(%e, "web host: the next page is not known"),
        }
    }
}

/// Start the task that keeps the host, when this server can show pages.
/// `data_dir`: SongPlayer's, where the browser's profile lives.
#[cfg_attr(test, mutants::skip)] // starts the real host
pub fn spawn(
    host: Arc<WebHost>,
    pool: SqlitePool,
    tools_dir: PathBuf,
    data_dir: PathBuf,
    shutdown: broadcast::Receiver<()>,
) {
    if !available() {
        return;
    }
    let files = match std::env::current_exe() {
        Ok(exe) => launch::Files::new(&exe, tools_dir, &data_dir),
        Err(e) => {
            warn!(%e, "web host: SongPlayer's own path is not known - no web pages");
            return;
        }
    };
    host.files_in(files.uploads.clone());
    #[cfg(windows)]
    tokio::spawn(async move {
        client::run(
            host,
            pool,
            &crate::presentation::web_address::System,
            client_win::Launcher::new(files),
            shutdown,
        )
        .await;
    });
    #[cfg(not(windows))]
    {
        let _ = (host, pool, shutdown, files);
        info!("web host: it runs on Windows only");
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
pub(crate) mod tests;
