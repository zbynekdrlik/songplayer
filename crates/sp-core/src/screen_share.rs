//! #360: sharing a notebook's screen / tab / window with its sound as the
//! program source `-3` "Zdieľanie NB" (design: #360 comment 7487172530,
//! ROZHODNUTÉ 7562879215).
//!
//! The wire, shared by the server and the tests (the browser's
//! `screen_share.js` writes the same bytes):
//!
//! - the first message is a TEXT [`Hello`] (JSON): who shares, the picture's
//!   codec and size, the sound's rate (`None`: a window share without sound);
//! - then BINARY frames `[kind u8][capture ts µs, i64 LE][payload]`: kind
//!   [`KIND_VIDEO_KEY`] / [`KIND_VIDEO_DELTA`] an H.264 access unit (Annex
//!   B), a large one in pieces ([`KIND_PART`], the last piece under its own
//!   kind); kind [`KIND_AUDIO`] interleaved stereo s16 LE PCM,
//!   [`KIND_SILENCE`] silence filled in for a quiet capture and
//!   [`KIND_TAKE_BACK`] such silence taken back. The stamps of both are on one
//!   clock (the page's), so the server places a picture against the sound it
//!   was captured with;
//! - a TEXT after the hello is a [`Control`];
//! - the server answers a TEXT [`ShareStatus`] JSON every second.
//!
//! WASM-safe: no I/O, no tokio. The status and its Slovak texts are the
//! dashboard's too.

use serde::{Deserialize, Serialize};

/// A key access unit (an IDR picture + its parameter sets).
pub const KIND_VIDEO_KEY: u8 = 1;
/// A delta access unit.
pub const KIND_VIDEO_DELTA: u8 = 2;
/// Interleaved stereo s16 LE PCM.
pub const KIND_AUDIO: u8 = 3;
/// Silence the page fills in while the capture delivers no sound (a quiet
/// notebook): the payload is the frame count, u32 LE.
pub const KIND_SILENCE: u8 = 4;
/// Filled silence taken back: the sound was late, not quiet (u32 LE frames,
/// off the end of what was filled last; the stamp is not read).
pub const KIND_TAKE_BACK: u8 = 5;
/// A piece of the next access unit: pieces, then the unit's last one under its
/// own kind (so the sound goes between the pieces of a large picture).
pub const KIND_PART: u8 = 6;
/// The most frames one fill or take-back names (4 s at 192 kHz).
pub const MAX_FILL_FRAMES: u32 = 768_000;
/// The kind byte + the capture stamp.
pub const HEADER_LEN: usize = 9;
/// The PCM is stereo.
pub const AUDIO_CHANNELS: usize = 2;
/// One stereo s16 frame, bytes.
pub const AUDIO_FRAME_BYTES: usize = 4;
/// The largest frame accepted (a 4K key frame at a high rate stays well
/// under it); a larger one ends the session.
pub const MAX_FRAME_BYTES: usize = 4_194_304; // 4 MiB
/// The sound's rates accepted.
pub const MIN_AUDIO_RATE: u32 = 8_000;
pub const MAX_AUDIO_RATE: u32 = 192_000;
/// The largest picture side accepted.
pub const MAX_VIDEO_SIDE: u32 = 4_096;
/// A close frame's reason, bytes: a control frame carries 125, two of them
/// the code.
pub const MAX_REASON_BYTES: usize = 123;
/// The longest sharer name kept (characters).
pub const MAX_NAME_CHARS: usize = 64;

/// One binary frame, borrowed from the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareFrame<'a> {
    Video {
        key: bool,
        ts_us: i64,
        data: &'a [u8],
    },
    Audio {
        ts_us: i64,
        pcm: &'a [u8],
    },
    Silence {
        ts_us: i64,
        frames: u32,
    },
    TakeBack {
        frames: u32,
    },
    Part {
        data: &'a [u8],
    },
}

/// Why a binary frame was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// Shorter than the header.
    Short(usize),
    /// An unknown kind byte.
    Kind(u8),
    /// No payload.
    Empty,
    /// PCM that is no whole number of stereo s16 frames.
    AudioLen(usize),
    /// Over [`MAX_FRAME_BYTES`].
    TooLarge(usize),
    /// A fill or take-back whose payload is no u32 of
    /// 1..=[`MAX_FILL_FRAMES`].
    Fill,
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::Short(n) => write!(f, "a frame of {n} bytes is shorter than its header"),
            FrameError::Kind(k) => write!(f, "unknown frame kind {k}"),
            FrameError::Empty => write!(f, "a frame with no payload"),
            FrameError::AudioLen(n) => write!(f, "PCM of {n} bytes is no whole stereo s16 frame"),
            FrameError::TooLarge(n) => write!(f, "a frame of {n} bytes is over the limit"),
            FrameError::Fill => write!(f, "a silence count that is not accepted"),
        }
    }
}

/// Parse one binary frame.
pub fn parse_frame(bytes: &[u8]) -> Result<ShareFrame<'_>, FrameError> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge(bytes.len()));
    }
    if bytes.len() < HEADER_LEN {
        return Err(FrameError::Short(bytes.len()));
    }
    let kind = bytes[0];
    let mut ts = [0u8; 8];
    ts.copy_from_slice(&bytes[1..HEADER_LEN]);
    let ts_us = i64::from_le_bytes(ts);
    let payload = &bytes[HEADER_LEN..];
    if !(KIND_VIDEO_KEY..=KIND_PART).contains(&kind) {
        return Err(FrameError::Kind(kind));
    }
    if payload.is_empty() {
        return Err(FrameError::Empty);
    }
    if kind == KIND_PART {
        return Ok(ShareFrame::Part { data: payload });
    }
    if kind == KIND_SILENCE || kind == KIND_TAKE_BACK {
        let frames = <[u8; 4]>::try_from(payload)
            .map(u32::from_le_bytes)
            .ok()
            .filter(|n| (1..=MAX_FILL_FRAMES).contains(n))
            .ok_or(FrameError::Fill)?;
        return Ok(if kind == KIND_SILENCE {
            ShareFrame::Silence { ts_us, frames }
        } else {
            ShareFrame::TakeBack { frames }
        });
    }
    if kind == KIND_AUDIO {
        if !payload.len().is_multiple_of(AUDIO_FRAME_BYTES) {
            return Err(FrameError::AudioLen(payload.len()));
        }
        return Ok(ShareFrame::Audio {
            ts_us,
            pcm: payload,
        });
    }
    Ok(ShareFrame::Video {
        key: kind == KIND_VIDEO_KEY,
        ts_us,
        data: payload,
    })
}

/// One binary frame's bytes (the browser's layout; the tests' sender).
pub fn encode_frame(kind: u8, ts_us: i64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.push(kind);
    out.extend_from_slice(&ts_us.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Interleaved s16 LE PCM appended to `out` as `f32` in [-1, 1).
pub fn pcm_s16_to_f32(pcm: &[u8], out: &mut Vec<f32>) {
    out.extend(
        pcm.as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0),
    );
}

/// The picture of a [`Hello`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoHello {
    /// The WebCodecs codec string (`avc1.42E028`).
    pub codec: String,
    pub width: u32,
    pub height: u32,
}

/// The sound of a [`Hello`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioHello {
    pub rate: u32,
    pub channels: u32,
}

/// The session's first message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// Must be `"hello"`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The sharer as the page names it (the browser and its OS).
    #[serde(default)]
    pub name: String,
    pub video: VideoHello,
    /// `None`: no sound (a window share).
    #[serde(default)]
    pub audio: Option<AudioHello>,
}

/// Why a [`Hello`] was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelloError {
    Json(String),
    Kind(String),
    Codec(String),
    Size(u32, u32),
    Rate(u32),
    Channels(u32),
}

impl std::fmt::Display for HelloError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HelloError::Json(e) => write!(f, "the hello is no valid JSON: {e}"),
            HelloError::Kind(k) => write!(f, "the first message is {k:?}, not a hello"),
            HelloError::Codec(c) => write!(f, "codec {c:?} is not H.264 (avc1.XXXXXX)"),
            HelloError::Size(w, h) => write!(f, "a picture of {w}x{h} is not accepted"),
            HelloError::Rate(r) => write!(f, "a sound rate of {r} Hz is not accepted"),
            HelloError::Channels(c) => write!(f, "{c} sound channels, not 2"),
        }
    }
}

/// Parse and check the session's first message: an H.264 ([`is_avc`]) picture
/// with even sides of 2..=[`MAX_VIDEO_SIDE`], stereo sound at
/// [`MIN_AUDIO_RATE`]..=[`MAX_AUDIO_RATE`]; the name trimmed to
/// [`MAX_NAME_CHARS`].
pub fn parse_hello(text: &str) -> Result<Hello, HelloError> {
    let mut hello: Hello =
        serde_json::from_str(text).map_err(|e| HelloError::Json(e.to_string()))?;
    if hello.kind != "hello" {
        return Err(HelloError::Kind(hello.kind));
    }
    if !is_avc(&hello.video.codec) {
        return Err(HelloError::Codec(hello.video.codec));
    }
    let side_ok = |s: u32| (2..=MAX_VIDEO_SIDE).contains(&s) && s.is_multiple_of(2);
    if !side_ok(hello.video.width) || !side_ok(hello.video.height) {
        return Err(HelloError::Size(hello.video.width, hello.video.height));
    }
    if let Some(a) = hello.audio {
        if !(MIN_AUDIO_RATE..=MAX_AUDIO_RATE).contains(&a.rate) {
            return Err(HelloError::Rate(a.rate));
        }
        if a.channels as usize != AUDIO_CHANNELS {
            return Err(HelloError::Channels(a.channels));
        }
    }
    hello.name = one_line(hello.name.trim(), MAX_NAME_CHARS);
    Ok(hello)
}

/// `avc1.` and its six hex digits (profile, constraints, level).
fn is_avc(codec: &str) -> bool {
    codec
        .strip_prefix("avc1.")
        .is_some_and(|p| p.len() == 6 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A client's text for a log line, a name or a close reason: at most `max`
/// characters, every control character (a line break) a space.
pub fn one_line(text: &str, max: usize) -> String {
    let plain = |c: char| if c.is_control() { ' ' } else { c };
    text.chars().take(max).map(plain).collect()
}

/// [`one_line`] of at most [`MAX_REASON_BYTES`], cut between two characters.
pub fn close_reason(text: &str) -> String {
    let mut reason = one_line(text, MAX_REASON_BYTES);
    reason.truncate(reason.floor_char_boundary(MAX_REASON_BYTES));
    reason
}

/// A text message after the hello.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// The capture's sound runs at this rate from now on (its first sound
    /// came at another rate than announced, or the shared surface changed).
    AudioRate(u32),
    /// The sharer breaks its sound off: its link is too far behind.
    SoundBreak,
    /// The heartbeat, or a message of a later page: only a sign of life.
    Alive,
}

/// Parse a text message after the hello: `{"type":"audio","rate":N}` with an
/// accepted rate, `{"type":"sound_break"}`; anything else is a sign of life.
pub fn parse_control(text: &str) -> Result<Control, HelloError> {
    #[derive(Deserialize)]
    struct Wire {
        #[serde(rename = "type")]
        kind: String,
        #[serde(default)]
        rate: u32,
    }
    match serde_json::from_str::<Wire>(text) {
        Ok(w) if w.kind == "audio" => {
            if (MIN_AUDIO_RATE..=MAX_AUDIO_RATE).contains(&w.rate) {
                Ok(Control::AudioRate(w.rate))
            } else {
                Err(HelloError::Rate(w.rate))
            }
        }
        Ok(w) if w.kind == "sound_break" => Ok(Control::SoundBreak),
        _ => Ok(Control::Alive),
    }
}

/// Whether a share socket's `Origin` may open it: the page must come from
/// the very host it calls (scheme ignored, a default port dropped, case
/// ignored). A request with no `Origin` is no browser page (a browser
/// always sends it on a WebSocket), so it is no foreign page either.
pub fn origin_allowed(origin: Option<&str>, host: Option<&str>) -> bool {
    let Some(origin) = origin else {
        return true;
    };
    let (Some((scheme, from)), Some(host)) = (origin.split_once("://"), host) else {
        return false;
    };
    let default_port = match scheme {
        "https" => ":443",
        "http" => ":80",
        _ => return false,
    };
    let bare = |h: &str| {
        h.strip_suffix(default_port)
            .unwrap_or(h)
            .to_ascii_lowercase()
    };
    !from.is_empty() && bare(from) == bare(host)
}

/// The share input's states.
pub const STATE_IDLE: &str = "idle";
pub const STATE_BUFFERING: &str = "buffering";
pub const STATE_PLAYING: &str = "playing";
pub const STATE_REFILLING: &str = "refilling";

/// The share input's telemetry: `share` on `GET /api/v1/program`, and the
/// status the session sends its sharer every second.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ShareStatus {
    /// The program-bus source id (`-3`).
    pub id: i64,
    pub label: String,
    /// [`STATE_IDLE`] (nobody shares), [`STATE_BUFFERING`] (filling to the
    /// target), [`STATE_PLAYING`], [`STATE_REFILLING`] (after an underrun).
    pub state: String,
    /// A sharer is connected.
    pub connected: bool,
    /// Its name (`None`: nobody).
    #[serde(default)]
    pub sharer: Option<String>,
    /// The share carries sound.
    pub has_audio: bool,
    /// The sound's rate as captured (0: none).
    pub audio_rate: u32,
    /// The sound buffered, ms (the playout buffer's depth).
    pub buffer_ms: f64,
    /// The depth the servo holds, ms (grows after an underrun).
    pub target_ms: f64,
    /// The resampler's correction, ppm.
    pub ppm: f64,
    /// The notebook's clock against the program's, ppm (0 until locked).
    pub rate_ppm: f64,
    pub locked: bool,
    /// Gaps in the sound since the start, each faded: the buffer ran out, or
    /// late sound came after its filled silence was played.
    pub underruns: u64,
    /// Last-resort skips of a backlog (each under a fade: a fault).
    pub skips: u64,
    /// Frames of sound a full buffer dropped.
    pub overflow_frames: u64,
    /// Frames of sound received since the start, and of silence the page
    /// filled in for a quiet capture (less what it took back).
    pub sound_frames: u64,
    pub filled_frames: u64,
    /// Access units the decoder refused.
    pub decode_errors: u64,
    /// Access units dropped unread (a queue over its bound, or waiting for
    /// a key frame after one).
    pub video_dropped: u64,
    /// The session's next picture must be a key unit: one was dropped or
    /// refused since the last key unit that decoded.
    #[serde(default)]
    pub needs_key: bool,
    /// Key units of the session decoded, refused or dropped. While the
    /// sharer sent more, one is on its way and no other is needed.
    #[serde(default)]
    pub keys_done: u64,
    /// Times the sharer broke its sound off since the start: its link
    /// carried less than the sound, so silence was sent (a loss).
    #[serde(default)]
    pub sound_breaks: u64,
    /// `sound_break` messages within 250 ms of a counted one: never from a
    /// working page, so neither a loss nor a WARN, only this count.
    #[serde(default)]
    pub sound_breaks_suppressed: u64,
    /// Pictures received in the last second.
    pub fps_in: f64,
    /// Pictures decoded since the start.
    pub pictures: u64,
    /// Pictures the input put on its boundaries since the start (on program
    /// or not: the share plays on off program).
    pub shown: u64,
    /// The last decoded picture's size (`"1920x1080"`).
    #[serde(default)]
    pub video_size: Option<String>,
    /// Sessions since the start.
    pub sessions: u64,
    /// Second sharers refused while one was connected.
    pub refused: u64,
    /// Grid boundaries the input serviced.
    pub boundaries: u64,
    /// Runs of more than 8 missed boundaries skipped.
    pub resyncs: u64,
    /// #360: the sharer's socket came through the Cloudflare tunnel (the
    /// public path), so its sound starts at the deepest target.
    #[serde(default)]
    pub tunnel: bool,
    /// #364: the AirPlay receiver (`None` before its task ran once).
    #[serde(default)]
    pub airplay: Option<crate::screen_share_airplay::AirplayStatus>,
    /// #429: the Miracast receiver (`None` before its task ran once).
    #[serde(default)]
    pub cast: Option<crate::screen_share_cast::CastStatus>,
}

impl ShareStatus {
    /// Whether the source can be cut to now (a sharer is connected).
    pub fn is_source(&self) -> bool {
        self.connected
    }
}

/// The state in Slovak for the panel.
pub fn state_sk(state: &str) -> &'static str {
    match state {
        STATE_BUFFERING => "Napĺňa sa zásobník",
        STATE_PLAYING => "Zdieľa sa",
        STATE_REFILLING => "Výpadok siete — čaká na dáta",
        _ => "Nikto nezdieľa",
    }
}

/// The panel's one status line: `Zdieľa sa · zásobník 412 ms · 0 výpadkov`.
pub fn status_line_sk(s: &ShareStatus) -> String {
    let mut line = state_sk(&s.state).to_string();
    if s.connected {
        if s.has_audio {
            line.push_str(&format!(" · zásobník {} ms", s.buffer_ms.round() as i64));
        } else {
            line.push_str(" · bez zvuku");
        }
        let gaps = underruns_sk(s.underruns + s.sound_breaks);
        line.push_str(&format!(" · {gaps}"));
    }
    line
}

/// `0 výpadkov`, `1 výpadok`, `3 výpadky`.
pub fn underruns_sk(n: u64) -> String {
    let word = match n {
        1 => "výpadok",
        2..=4 => "výpadky",
        _ => "výpadkov",
    };
    format!("{n} {word}")
}

/// What the browser can share, for the panel (Chrome offers no region: a
/// window is the crop).
pub const CHOICES_SK: &str = "Chrome ponúkne: kartu (so zvukom tej karty), okno (bez zvuku) alebo celú obrazovku (so zvukom systému). Výrez nie je — zdieľajte okno.";

/// Why the button is off on a page that is no secure context
/// (`http://sp.local`): the browser offers no screen capture there. #404:
/// `name` is the node's own https name (`web_tls.name` on the status), `None`
/// while it has none.
pub fn insecure_sk(name: Option<&str>) -> String {
    let address = name.map(|n| format!(" ({n})")).unwrap_or_default();
    format!(
        "Zdieľanie funguje len cez https adresu{address} — na http adrese ho prehliadač nepovolí."
    )
}

/// #360 owner trial #1: what the page says about the sound. A tab's sound
/// stops playing on the notebook (`suppressLocalAudioPlayback`); a whole
/// screen / window shares Windows' whole mix, which no web page can keep
/// off the notebook's speakers (ROZHODNUTÉ 10.12.2026: a jack in the
/// headphone output, no virtual cable, no helper).
pub const SOUND_NOTE_SK: &str = "Zvuk: pri karte hrá len do MediaPlayera. Pri celej obrazovke alebo okne je to celý zvuk Windows a hrá aj z notebooku — aby reproduktory mlčali, zapojte niečo do slúchadlového výstupu (jack). Hlasitosť notebooku nechajte na 100 %.";

/// #360 owner trial #2: the source the page remembers to go back to — the
/// last source it saw on program that was not the share itself (`None`
/// on program = nothing selected: keep what was remembered).
pub fn remember_back(remembered: Option<i64>, on_program: Option<i64>) -> Option<i64> {
    match on_program {
        Some(s) if s != crate::config::PROGRAM_SHARE_ID => Some(s),
        _ => remembered,
    }
}

/// Where "back" cuts: the remembered source, or Blank (SongPlayer's own
/// black, always accepted) when the page never saw one (the share was on
/// program already when it loaded).
pub fn cut_back_target(remembered: Option<i64>) -> i64 {
    match remembered {
        Some(s) if s != crate::config::PROGRAM_SHARE_ID => s,
        _ => crate::config::PROGRAM_BLANK_ID,
    }
}

/// The page's program line.
pub fn program_line_sk(on_program: Option<i64>) -> &'static str {
    if on_program == Some(crate::config::PROGRAM_SHARE_ID) {
        "● Zdieľanie NB je na programe"
    } else {
        "○ Zdieľanie NB nie je na programe"
    }
}

/// The back button: `Späť na program: ytslow`.
pub fn cut_back_label_sk(name: &str) -> String {
    format!("Späť na program: {name}")
}

#[cfg(test)]
#[path = "screen_share_tests.rs"]
mod tests;
