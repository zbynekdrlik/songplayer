//! An Android phone's sound: Opus packets (RFC 7587: one per RTP packet) →
//! stereo `f32` at 48 kHz, through libopus. A mono stream decodes to both
//! channels.
//!
//! libopus and not the pure-Rust `opus-decoder` 0.1.1: both pass RFC 8251's
//! twelve vectors, but that one decodes music at 1 to 3 times real time
//! against libopus' 120 to 350 (25.12.2026, #364).

use opus::{Channels, Decoder};

use crate::screen_share::phone::kind::RTSP_AUDIO_RATE;

/// The longest Opus packet, 120 ms at 48 kHz, in frames (RFC 6716 §3.2).
pub const MAX_PACKET_FRAMES: usize = 5_760;

pub struct Sound {
    decoder: Decoder,
    pcm: Vec<f32>,
}

impl Sound {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            decoder: Decoder::new(RTSP_AUDIO_RATE, Channels::Stereo).map_err(|e| e.to_string())?,
            pcm: vec![0.0; MAX_PACKET_FRAMES * 2],
        })
    }

    /// One packet's samples, interleaved; `None` for one that is no Opus.
    pub fn decode(&mut self, packet: &[u8]) -> Option<&[f32]> {
        if packet.is_empty() {
            // libopus would conceal a loss, and nothing was lost on TCP
            return None;
        }
        let frames = self
            .decoder
            .decode_float(packet, &mut self.pcm, false)
            .ok()?;
        Some(&self.pcm[..frames * 2])
    }
}

#[cfg(test)]
#[path = "sound_tests.rs"]
pub(crate) mod tests;
