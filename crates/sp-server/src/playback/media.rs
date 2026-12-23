//! What a Play plays: a song's two files, or a web page's pictures and sound
//! (#415). The engine's one look-up of it, for every way a Play comes about.

use std::path::PathBuf;
use std::sync::Arc;

use sqlx::SqlitePool;
use tracing::warn;

use super::PlaybackEngine;
use crate::db::models::get_song_paths;
use crate::presentation::store::is_web_page;
use crate::web_host::feed::Feed;
use crate::web_host::{LiveError, WebHost};

#[derive(Clone)]
pub enum Media {
    /// The video sidecar (`.mp4`) and the audio sidecar (`.flac`).
    Files {
        video: PathBuf,
        audio: PathBuf,
    },
    Page(Arc<Feed>),
}

impl std::fmt::Debug for Media {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Media::Files { video, audio } => write!(f, "{} + {}", video.display(), audio.display()),
            Media::Page(_) => f.write_str("a web page"),
        }
    }
}

impl Media {
    pub fn files(video: impl Into<PathBuf>, audio: impl Into<PathBuf>) -> Self {
        Media::Files {
            video: video.into(),
            audio: audio.into(),
        }
    }
}

/// Whether `video_id` can play now: its files are there, or it is a web page
/// and this server shows pages.
pub async fn can_play(pool: &SqlitePool, video_id: i64) -> Result<bool, sqlx::Error> {
    if crate::web_host::available() && is_web_page(pool, video_id).await? {
        return Ok(true);
    }
    Ok(get_song_paths(pool, video_id).await?.is_some())
}

/// Why nothing plays.
#[derive(Debug, thiserror::Error)]
enum NoMedia {
    #[error("the store: {0}")]
    Store(#[from] sqlx::Error),
    #[error("it has no files (not normalized?)")]
    NoFiles,
    #[error(transparent)]
    Page(#[from] LiveError),
}

impl PlaybackEngine {
    /// The page host the presentations' web pages play from. Without it they
    /// do not play.
    pub fn set_web_host(&mut self, host: Arc<WebHost>) {
        self.web_host = crate::web_host::available().then_some(host);
    }

    /// What `video_id` of `playlist_id` plays, as its presentation item `item`
    /// when it is one. A web page is loaded, or used on, and is this
    /// playlist's live one. `None` (logged): nothing to play.
    pub(super) async fn media(
        &self,
        playlist_id: i64,
        video_id: i64,
        item: Option<i64>,
    ) -> Option<Media> {
        self.look_up(playlist_id, video_id, item)
            .await
            .inspect_err(|e| warn!(playlist_id, video_id, ?item, %e, "nothing to play - ignored"))
            .ok()
    }

    async fn look_up(
        &self,
        playlist_id: i64,
        video_id: i64,
        item: Option<i64>,
    ) -> Result<Media, NoMedia> {
        let files = get_song_paths(&self.pool, video_id).await?;
        let of_page = self.web_host.as_ref().zip(item);
        match (files, of_page) {
            (Some((video, audio)), of_page) => {
                if let Some((host, item)) = of_page {
                    host.item_live(&self.pool, playlist_id, item).await;
                }
                Ok(Media::files(video, audio))
            }
            (None, Some((host, item))) if is_web_page(&self.pool, video_id).await? => {
                let feed = host.page_live(&self.pool, playlist_id, item).await?;
                Ok(Media::Page(feed))
            }
            (None, _) => Err(NoMedia::NoFiles),
        }
    }

    /// `playlist_id` plays nothing now: its page stays loaded, muted.
    pub(super) fn leave_page(&self, playlist_id: i64) {
        if let Some(host) = &self.web_host {
            host.leave_program(playlist_id);
        }
    }
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;
