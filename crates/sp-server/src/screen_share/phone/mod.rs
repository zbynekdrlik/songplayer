//! #364: what every phone's cast shares, whichever way it comes (`airplay`:
//! an iPhone / iPad through UxPlay; `rtsp`: an Android phone's app): RTP
//! packets, the H.264 depacketizer, the feed into the one share session and
//! what a cast measured of itself.

pub mod feed;
pub mod h264_depay;
pub mod kind;
pub mod rtp;
pub mod tally;
