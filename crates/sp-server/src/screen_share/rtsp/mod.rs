//! #364: an Android phone casting its screen with sound, as a sharer of the
//! share source `-3` (design: #364, 25.12.2026).
//!
//! The phone runs ScreenStream (MIT, free; its "RTSP, client mode"), which
//! publishes to a server of ours: OPTIONS, ANNOUNCE with an SDP, SETUP for
//! each stream, RECORD, then H.264 and Opus in RTP packets inside the same
//! TCP connection. Any other RTSP publisher that sends the same two works
//! too; the tests use ffmpeg.
//!
//! - [`offer`]: what the SDP offers and whether SongPlayer takes it;
//! - [`dialogue`]: a request in, an answer out, with no socket;
//! - [`sound`]: Opus → PCM;
//! - [`conn`]: one phone's connection on its own thread;
//! - [`task`]: listens on the LAN address while phones are let in.
//!
//! The phones' switch and PIN are AirPlay's: one "phones may cast" for both.

pub mod conn;
pub mod dialogue;
pub mod offer;
pub mod sound;
pub mod task;
