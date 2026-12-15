//! #360: one sharer's WebSocket session, message by message (the wire:
//! `sp_core::screen_share`). The axum glue (`api/screen_share.rs`) only
//! moves messages; every decision is here, tested without a socket.
//!
//! - The first message must be a TEXT hello ([`parse_hello`]); anything
//!   else, or a refused hello, closes with [`CLOSE_BAD`].
//! - A hello while another sharer is connected closes with [`CLOSE_BUSY`]
//!   naming who shares (counted as `refused`).
//! - After it: binary frames only — a picture to the decode queue (stamped
//!   with its arrival), sound to the playout buffer. A refused frame closes
//!   with [`CLOSE_BAD`]. A text message names a new sound rate or a
//!   break of the sound, or is only a sign of life (the page's heartbeat).
//! - [`Session::end`] (the socket closed, by either side) releases the
//!   session: the input fades its sound out and shows its standby black.

use std::sync::Arc;

use sp_core::screen_share::{
    Control, MAX_FRAME_BYTES, ShareFrame, close_reason, parse_control, parse_frame, parse_hello,
    pcm_s16_to_f32,
};
use tracing::{info, warn};

use super::ShareShared;
use super::audio_stage::SharePath;
use super::video::AccessUnit;

/// A wrong first message, a refused hello or frame.
pub const CLOSE_BAD: u16 = 4400;
/// Another sharer is connected.
pub const CLOSE_BUSY: u16 = 4409;
/// The sharer sent nothing for too long (a notebook asleep).
pub const CLOSE_IDLE: u16 = 4408;

/// Why the session closes its socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Close {
    pub code: u16,
    pub reason: String,
}

/// One message from the socket.
#[derive(Clone, Copy, Debug)]
pub enum Incoming<'a> {
    Text(&'a str),
    Binary(&'a [u8]),
}

/// See the module doc.
pub struct Session {
    shared: Arc<ShareShared>,
    /// How its socket came (#360).
    path: SharePath,
    generation: Option<u64>,
    samples: Vec<f32>,
    /// The pieces of the access unit under way.
    parts: Vec<u8>,
}

impl Session {
    /// A LAN session (the tests' shorthand; production names its path).
    #[cfg(test)]
    pub fn new(shared: Arc<ShareShared>) -> Self {
        Self::on(shared, SharePath::Lan)
    }

    /// A session whose socket came by `path` (#360: the tunnel's sound starts
    /// deeper).
    pub fn on(shared: Arc<ShareShared>, path: SharePath) -> Self {
        Self {
            shared,
            path,
            generation: None,
            samples: Vec::new(),
            parts: Vec::new(),
        }
    }

    /// The shared state (the status the glue sends the sharer).
    pub fn shared(&self) -> &Arc<ShareShared> {
        &self.shared
    }

    /// The session's generation once its hello was taken.
    pub fn generation(&self) -> Option<u64> {
        self.generation
    }

    /// One message, arrived at `arrival_us` (the program wall, µs).
    pub fn on_message(&mut self, msg: Incoming<'_>, arrival_us: i64) -> Result<(), Close> {
        let Some(generation) = self.generation else {
            return self.on_first(msg);
        };
        let bytes = match msg {
            Incoming::Binary(bytes) => bytes,
            Incoming::Text(text) => {
                match parse_control(text).map_err(|e| bad(e.to_string()))? {
                    Control::AudioRate(rate) => {
                        info!(generation, rate, "screen share: the sound's rate changed");
                        self.shared.set_audio_rate(generation, rate);
                    }
                    Control::SoundBreak => {
                        self.shared.note_sound_break(generation, arrival_us);
                    }
                    Control::Alive => {}
                }
                return Ok(());
            }
        };
        let frame = parse_frame(bytes).map_err(|e| bad(e.to_string()))?;
        match frame {
            ShareFrame::Part { data } => self.add_part(data)?,
            ShareFrame::Video { key, ts_us, data } => {
                self.add_part(data)?;
                let au = AccessUnit {
                    key,
                    ts_us,
                    data: std::mem::take(&mut self.parts),
                };
                self.shared.push_video(generation, au, arrival_us);
            }
            ShareFrame::Audio { ts_us, pcm } => {
                self.samples.clear();
                pcm_s16_to_f32(pcm, &mut self.samples);
                self.shared.push_audio(generation, ts_us, &self.samples);
            }
            ShareFrame::Silence { ts_us, frames } => {
                self.shared.push_silence(generation, ts_us, frames);
            }
            ShareFrame::TakeBack { frames } => {
                self.shared.take_back_silence(generation, frames);
            }
        }
        Ok(())
    }

    /// One more piece of the access unit under way, which as a whole is
    /// bound like one message.
    fn add_part(&mut self, data: &[u8]) -> Result<(), Close> {
        if self.parts.len() + data.len() > MAX_FRAME_BYTES {
            return Err(bad("an access unit over the limit".to_string()));
        }
        self.parts.extend_from_slice(data);
        Ok(())
    }

    fn on_first(&mut self, msg: Incoming<'_>) -> Result<(), Close> {
        let Incoming::Text(text) = msg else {
            return Err(bad("the first message must be the hello".to_string()));
        };
        let hello = parse_hello(text).map_err(|e| bad(e.to_string()))?;
        match self.shared.claim_on(&hello, self.path) {
            Ok(generation) => {
                info!(
                    generation,
                    sharer = %hello.name,
                    path = ?self.path,
                    width = hello.video.width,
                    height = hello.video.height,
                    codec = %hello.video.codec,
                    audio_rate = ?hello.audio.map(|a| a.rate),
                    "screen share: session started"
                );
                self.generation = Some(generation);
                Ok(())
            }
            Err(on) => {
                warn!(sharer = %hello.name, sharing = %on, "screen share: refused — another sharer is connected");
                Err(Close {
                    code: CLOSE_BUSY,
                    reason: close_reason(&format!("už zdieľa: {on}")),
                })
            }
        }
    }

    /// The socket closed: release the session.
    pub fn end(&mut self) {
        if let Some(generation) = self.generation.take() {
            self.shared.release(generation);
            info!(generation, "screen share: session ended");
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.end();
    }
}

fn bad(reason: String) -> Close {
    // It can quote the client's own text, so it is cut before it is logged.
    let reason = close_reason(&reason);
    warn!(%reason, "screen share: closing the session");
    Close {
        code: CLOSE_BAD,
        reason,
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
