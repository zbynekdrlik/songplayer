//! The received samples as the share's messages (`sp_core::screen_share`).
//!
//! Windows' media source marks every access unit a clean point, so a key
//! unit is told by its own NAL units. The session's hello needs the picture's
//! codec, which stands in the first parameter set: until a key unit with one
//! arrived nothing is sent, neither picture nor sound.

use sp_core::screen_share::{
    AudioHello, Hello, KIND_AUDIO, KIND_VIDEO_DELTA, KIND_VIDEO_KEY, VideoHello, encode_frame,
};

/// H.264 NAL unit types.
const NAL_IDR: u8 = 5;
const NAL_SPS: u8 = 7;

/// One message for the WebSocket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    Text(String),
    Binary(Vec<u8>),
}

/// The NAL units of an Annex B access unit, without their start codes.
pub fn nal_units(au: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = after_start_code(au);
    std::iter::from_fn(move || {
        let unit = rest?;
        let end = start_code(unit);
        rest = end.and_then(|e| after_start_code(&unit[e..]));
        let unit = &unit[..end.unwrap_or(unit.len())];
        // The zero of a four-byte start code, or trailing zeros.
        let len = unit.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
        Some(&unit[..len])
    })
    .filter(|u| !u.is_empty())
}

fn start_code(bytes: &[u8]) -> Option<usize> {
    bytes.windows(3).position(|w| w == [0, 0, 1])
}

fn after_start_code(bytes: &[u8]) -> Option<&[u8]> {
    start_code(bytes).map(|i| &bytes[i + 3..])
}

/// The unit holds an IDR picture.
pub fn is_key(au: &[u8]) -> bool {
    nal_units(au).any(|n| n[0] & 0x1f == NAL_IDR)
}

/// The WebCodecs codec string of the unit's parameter set.
pub fn codec(au: &[u8]) -> Option<String> {
    let sps = nal_units(au).find(|n| n[0] & 0x1f == NAL_SPS && n.len() >= 4)?;
    Some(format!("avc1.{:02X}{:02X}{:02X}", sps[1], sps[2], sps[3]))
}

/// What the hello says besides the codec.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// `None`: the cast has no sound.
    pub audio_rate: Option<u32>,
}

/// One cast, from its first key unit on.
pub struct Cast {
    stream: Stream,
    started: bool,
}

impl Cast {
    pub fn new(stream: Stream) -> Self {
        Self {
            stream,
            started: false,
        }
    }

    /// An access unit, stamped on the cast's clock.
    pub fn video(&mut self, ts_us: i64, au: &[u8]) -> Vec<Out> {
        let key = is_key(au);
        let mut out = Vec::new();
        if !self.started {
            let Some(codec) = codec(au).filter(|_| key) else {
                return out;
            };
            self.started = true;
            out.push(Out::Text(self.hello(codec)));
        }
        let kind = if key {
            KIND_VIDEO_KEY
        } else {
            KIND_VIDEO_DELTA
        };
        out.push(Out::Binary(encode_frame(kind, ts_us, au)));
        out
    }

    /// Interleaved stereo s16 LE sound, stamped on the same clock.
    pub fn audio(&mut self, ts_us: i64, pcm: &[u8]) -> Option<Out> {
        (self.started && self.stream.audio_rate.is_some() && !pcm.is_empty())
            .then(|| Out::Binary(encode_frame(KIND_AUDIO, ts_us, pcm)))
    }

    fn hello(&self, codec: String) -> String {
        let hello = Hello {
            kind: "hello".into(),
            name: self.stream.name.clone(),
            video: VideoHello {
                codec,
                width: self.stream.width,
                height: self.stream.height,
            },
            audio: self
                .stream
                .audio_rate
                .map(|rate| AudioHello { rate, channels: 2 }),
        };
        serde_json::json!(hello).to_string()
    }
}

/// The sign of life for the server (it closes a socket silent for 15 s).
pub fn heartbeat() -> Out {
    Out::Text(r#"{"type":"alive"}"#.into())
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
