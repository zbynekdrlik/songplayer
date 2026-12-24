//! What a Play plays: a song's two files, or a web page's or an NDI input's
//! pictures and sound (#415). The engine's one look-up of it, for every way a Play comes about.

use std::path::PathBuf;
use std::sync::Arc;

use sqlx::SqlitePool;
use tracing::warn;

use super::PlaybackEngine;
use super::ndi_item::LiveNdi;
use crate::db::models::get_song_paths;
use crate::presentation::ndi::ndi_input;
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
    Ndi(Arc<LiveNdi>),
}

impl std::fmt::Debug for Media {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Media::Files { video, audio } => write!(f, "{} + {}", video.display(), audio.display()),
            Media::Page(_) => f.write_str("a web page"),
            Media::Ndi(live) => write!(f, "NDI {}", live.settings().source),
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

/// Whether `video_id` can play now: its files are there, it is an NDI input,
/// or it is a web page and this server shows pages.
pub async fn can_play(pool: &SqlitePool, video_id: i64) -> Result<bool, sqlx::Error> {
    if crate::web_host::available() && is_web_page(pool, video_id).await? {
        return Ok(true);
    }
    if ndi_input(pool, video_id).await?.is_some() {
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
        let found = self.look_up(playlist_id, video_id, item).await;
        let media = found
            .inspect_err(|e| warn!(playlist_id, video_id, ?item, %e, "nothing to play - ignored"))
            .ok()?;
        let live = match &media {
            Media::Ndi(live) => Some(live.clone()),
            _ => None,
        };
        self.ndi_health_registry.set_ndi_item(playlist_id, live);
        Some(media)
    }

    async fn look_up(
        &self,
        playlist_id: i64,
        video_id: i64,
        item: Option<i64>,
    ) -> Result<Media, NoMedia> {
        let of_page = self.web_host.as_ref().zip(item);
        let other = match get_song_paths(&self.pool, video_id).await? {
            Some((video, audio)) => Some(Media::files(video, audio)),
            None => match (ndi_input(&self.pool, video_id).await?, item) {
                (Some(settings), Some(item)) => {
                    let listed = self.program.get().map(|bus| bus.max().ndi.discover.clone());
                    let live = LiveNdi::new(item, settings, self.ndi.clone());
                    Some(Media::Ndi(Arc::new(live.listed_by(listed))))
                }
                _ => None,
            },
        };
        match (other, of_page) {
            (Some(media), of_page) => {
                if let Some((host, item)) = of_page {
                    host.item_live(&self.pool, playlist_id, item).await;
                }
                Ok(media)
            }
            (None, Some((host, item))) if is_web_page(&self.pool, video_id).await? => {
                let feed = host.page_live(&self.pool, playlist_id, item).await?;
                Ok(Media::Page(feed))
            }
            (None, _) => Err(NoMedia::NoFiles),
        }
    }

    /// `playlist_id` plays nothing now: its page stays loaded, muted; its NDI
    /// input goes with its pipeline's item.
    pub(super) fn leave_page(&self, playlist_id: i64) {
        self.ndi_health_registry.set_ndi_item(playlist_id, None);
        if let Some(host) = &self.web_host {
            host.leave_program(playlist_id);
        }
    }
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;
