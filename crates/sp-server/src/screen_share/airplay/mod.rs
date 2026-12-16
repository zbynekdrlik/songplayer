//! #364: an iPhone / iPad casting its screen with sound over AirPlay, as a
//! sharer of the share source `-3` (#360's machinery: one sharer at a time,
//! the same playout buffer, drift stage, decoder and grid input).
//!
//! UxPlay (GPL-3.0, a separate child process, design #364 comments
//! 7493203413 / 7756926929) receives the AirPlay session and forwards the
//! decrypted H.264 (`-vrtp`) and the decoded sound as L16 (`-artp`) to
//! loopback ports; this module takes those RTP streams.

pub mod child;
pub mod feed;
pub mod h264_depay;
pub mod receiver;
pub mod rtp;
