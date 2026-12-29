//! #364: a phone's cast (`airplay`: an iPhone / iPad through UxPlay): RTP
//! packets, the H.264 depacketizer, the feed into the one share session and
//! what a cast measured of itself.

pub mod feed;
pub mod h264_depay;
pub mod kind;
pub mod rtp;
pub mod tally;

use std::path::PathBuf;
use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::broadcast;

use super::ShareShared;

/// Start the phones' receivers.
#[cfg_attr(test, mutants::skip)] // a spawn of the receivers' own tasks
pub fn spawn(
    pool: &SqlitePool,
    share: Arc<ShareShared>,
    tools_dir: PathBuf,
    shutdown: &broadcast::Sender<()>,
) {
    super::airplay::task::spawn(pool.clone(), share.clone(), tools_dir, shutdown.subscribe());
    super::cast::spawn(pool.clone(), share, shutdown.subscribe());
}
