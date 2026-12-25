//! #364: an iPhone / iPad casting its screen with sound over AirPlay, as a
//! sharer of the share source `-3` (#360's machinery: one sharer at a time,
//! the same playout buffer, drift stage, decoder and grid input).
//!
//! UxPlay (GPL-3.0, a separate child process, design #364 comments
//! 7493203413 / 7756926929) receives the AirPlay session and forwards the
//! decrypted H.264 (`-vrtp`) and the decoded sound as L16 (`-artp`) to
//! loopback ports; this module takes those RTP streams.

pub mod bundle;
pub mod child;
#[cfg(windows)]
#[path = "child_win.rs"]
mod child_win;
pub mod feed;
pub mod h264_depay;
pub mod receiver;
pub mod rtp;
pub mod tally;
pub mod task;

/// The real UxPlay launcher for `bundle` (`None` off Windows).
#[cfg_attr(test, mutants::skip)]
pub fn child_launcher(
    bundle: child::Bundle,
    tools_dir: &std::path::Path,
) -> Option<Box<dyn child::Launcher>> {
    #[cfg(windows)]
    {
        Some(Box::new(child_win::WinLauncher::new(bundle, tools_dir)))
    }
    #[cfg(not(windows))]
    {
        let _ = (bundle, tools_dir);
        None
    }
}
