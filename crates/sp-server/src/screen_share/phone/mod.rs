//! #364: what every phone's cast shares, whichever way it comes (`airplay`:
//! an iPhone / iPad through UxPlay; `rtsp`: an Android phone's app): RTP
//! packets, the H.264 depacketizer, the feed into the one share session and
//! what a cast measured of itself.

pub mod feed;
pub mod h264_depay;
pub mod kind;
pub mod lipsync;
pub mod rtp;
pub mod tally;

use std::path::PathBuf;
use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::broadcast;

use super::ShareShared;

/// Start the receivers of every kind of phone.
#[cfg_attr(test, mutants::skip)] // two spawns of the receivers' own tasks
pub fn spawn(
    pool: &SqlitePool,
    share: Arc<ShareShared>,
    tools_dir: PathBuf,
    shutdown: &broadcast::Sender<()>,
) {
    super::rtsp::task::spawn(pool.clone(), share.clone(), shutdown.subscribe());
    super::airplay::task::spawn(pool.clone(), share, tools_dir, shutdown.subscribe());
}
