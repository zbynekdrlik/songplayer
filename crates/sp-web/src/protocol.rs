//! What SongPlayer and the page host say to each other over the host's pipe.
//!
//! A frame is its length (u32, little-endian, the kind byte included), one
//! kind byte and the body: JSON for everything but sound, which is
//! [`Sound`]'s own binary form. A length is judged before memory is
//! allocated, and a body is read into the typed enums below, never into a
//! free JSON value.
//!
//! The first frame is SongPlayer's [`Command::Start`]; the host starts CEF
//! with it and answers [`Event::Hello`]. A page is named by [`Page`]: its
//! `web_pages.id` and SongPlayer's number of this opening, so that what an
//! already closed page still says is told apart.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::ask::{Answer, Question};
use crate::reach::Reach;
use crate::short::shorten;
use crate::switches::Gpu;

/// Both sides must have the same: they are installed together.
pub const PROTOCOL: u32 = 6;
/// The host's command line switch that names the pipe.
pub const PIPE_SWITCH: &str = "sp-pipe";
/// The host says [`Event::Alive`] this often, from the thread that runs its
/// browser.
pub const ALIVE_EVERY_MS: u64 = 500;

/// The largest JSON body. An address has at most 2048 characters, a CSS
/// 8000, a text [`MAX_TEXT`].
pub const MAX_JSON: usize = 65_536;
/// The most characters one [`Input::Text`] holds.
pub const MAX_TEXT: usize = 4_096;
/// What a marked text may take of a message, in JSON; the rest is the names.
const MAX_MARKED: usize = MAX_JSON - 256;
/// The longest sound block: 100 ms at 48 kHz.
pub const MAX_SOUND_FRAMES: usize = 4_800;
/// The most textures one [`Textures`] names.
pub const MAX_SLOTS: usize = 8;

const KIND_JSON: u8 = 1;
const KIND_SOUND: u8 = 2;
/// A sound body before its samples: page, opening, time.
const SOUND_HEAD: usize = 24;
const MAX_BODY: usize = SOUND_HEAD + MAX_SOUND_FRAMES * 8;

/// One opening of a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Page {
    /// Its `web_pages.id`.
    pub id: i64,
    /// Which opening, counted by SongPlayer over all pages.
    pub run: u64,
}

/// What a page is drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    pub width: u32,
    pub height: u32,
    pub zoom_percent: u32,
}

/// SongPlayer → host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    /// The first frame, before CEF starts.
    Start {
        protocol: u32,
        /// The one persistent profile (logins), absolute.
        profile_dir: PathBuf,
        /// CEF's own log goes here, absolute.
        log_dir: PathBuf,
        /// This PC's addresses now, blocked in the browser's resolver.
        reach: Reach,
        /// SongPlayer's proxy on 127.0.0.1, the browser's only way to the
        /// network.
        proxy: u16,
        gpu: Gpu,
    },
    Open {
        page: Page,
        url: String,
        view: View,
        /// Rules over every document's own, empty = none.
        css: String,
    },
    Close {
        page: Page,
    },
    Navigate {
        page: Page,
        url: String,
    },
    SetView {
        page: Page,
        view: View,
    },
    SetCss {
        page: Page,
        css: String,
    },
    Input {
        page: Page,
        input: Input,
    },
    /// Whether somebody looks at the page: only then it may ask. `on: false`
    /// also cancels what it asked.
    Watch {
        page: Page,
        on: bool,
    },
    /// To its question `ask`; nothing happens when that is over.
    Answer {
        page: Page,
        ask: u64,
        answer: Answer,
    },
    /// Close every page, write the logins to the disk and end.
    Quit,
}

/// What a person does with a page. Coordinates are page pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    /// The mouse goes there; after a [`Self::Press`] with the button held.
    Move {
        x: i32,
        y: i32,
    },
    /// A left click; `count`: which one of a fast row at that point, 2 = the
    /// second of a double click.
    Click {
        x: i32,
        y: i32,
        #[serde(default = "once")]
        count: u8,
    },
    /// The left button goes down there and stays down, to mark or to drag;
    /// `count` as in [`Self::Click`].
    Press {
        x: i32,
        y: i32,
        #[serde(default = "once")]
        count: u8,
    },
    /// The held button goes up there.
    Release {
        x: i32,
        y: i32,
    },
    /// Turning the wheel; `dy` below zero goes down the page.
    Scroll {
        x: i32,
        y: i32,
        #[serde(default)]
        dx: i32,
        #[serde(default)]
        dy: i32,
    },
    Key {
        key: Key,
    },
    /// Finished text, as from an IME, to where the cursor is.
    Text {
        text: String,
    },
    Back,
    Reload,
}

fn once() -> u8 {
    1
}

/// The most clicks that count as one row (a triple click marks a paragraph).
pub const MAX_CLICKS: u8 = 3;

/// One press of a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stroke {
    /// Its Windows virtual key code.
    pub code: i32,
    /// The character it also types.
    pub character: Option<u16>,
    pub shift: bool,
}

/// The key that types `text`, for one plain letter or digit: a page's
/// shortcut hears only keys, and in a text field the key types the same.
/// Everything else goes to the page as finished text, whatever the PC's
/// keyboard layout has.
pub fn stroke(text: &str) -> Option<Stroke> {
    let &[letter] = text.as_bytes() else {
        return None;
    };
    letter.is_ascii_alphanumeric().then(|| Stroke {
        code: i32::from(letter.to_ascii_uppercase()),
        character: Some(u16::from(letter)),
        shift: letter.is_ascii_uppercase(),
    })
}

/// The keys that are no text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    Enter,
    Tab,
    Backspace,
    Delete,
    Escape,
    Space,
    Left,
    Up,
    Right,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

impl Key {
    pub fn stroke(self) -> Stroke {
        Stroke {
            code: self.code(),
            character: self.character(),
            shift: false,
        }
    }

    /// Its Windows virtual key code.
    pub fn code(self) -> i32 {
        match self {
            Self::Backspace => 0x08,
            Self::Tab => 0x09,
            Self::Enter => 0x0D,
            Self::Escape => 0x1B,
            Self::Space => 0x20,
            Self::PageUp => 0x21,
            Self::PageDown => 0x22,
            Self::End => 0x23,
            Self::Home => 0x24,
            Self::Left => 0x25,
            Self::Up => 0x26,
            Self::Right => 0x27,
            Self::Down => 0x28,
            Self::Delete => 0x2E,
        }
    }

    /// The character the key also types, where it has one.
    pub fn character(self) -> Option<u16> {
        match self {
            Self::Enter => Some(0x0D),
            Self::Space => Some(0x20),
            _ => None,
        }
    }
}

/// Why an input is refused before it is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    /// The point is not on the page.
    Outside,
    /// No click, or more than [`MAX_CLICKS`].
    Clicks,
    /// No character, or more than [`MAX_TEXT`].
    Text,
}

impl Input {
    /// Whether it can be done on a page of `width`×`height`.
    pub fn check(&self, width: u32, height: u32) -> Result<(), InputError> {
        let on = |v: i32, size: u32| u32::try_from(v).is_ok_and(|v| v < size);
        match self {
            Self::Click { count, .. } | Self::Press { count, .. }
                if !(1..=MAX_CLICKS).contains(count) =>
            {
                Err(InputError::Clicks)
            }
            Self::Move { x, y }
            | Self::Click { x, y, .. }
            | Self::Press { x, y, .. }
            | Self::Release { x, y }
            | Self::Scroll { x, y, .. } => {
                if on(*x, width) && on(*y, height) {
                    Ok(())
                } else {
                    Err(InputError::Outside)
                }
            }
            Self::Text { text } if !(1..=MAX_TEXT).contains(&text.chars().count()) => {
                Err(InputError::Text)
            }
            Self::Text { .. } | Self::Key { .. } | Self::Back | Self::Reload => Ok(()),
        }
    }
}

/// How the pixels of a picture lie in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pixels {
    Bgra8,
    Rgba8,
}

/// A new set of the page's shared Direct3D 11 textures; the older set is
/// gone. Each texture has a keyed mutex with the one key 0: who holds it may
/// use the texture. The host never waits for a slot, it takes another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Textures {
    /// Counted by the host over all pages.
    pub set: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    /// The adapter they are on: `LUID.HighPart << 32 | LUID.LowPart`.
    pub adapter: i64,
    /// NT handles in the HOST's process: SongPlayer duplicates them.
    pub handles: Vec<u64>,
}

/// The newest picture is in slot `slot` of set `set`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    pub set: u64,
    pub slot: usize,
    /// When CEF gave it, on the PC's one counter (QPC), 100 ns.
    pub at_100ns: i64,
}

/// Host → SongPlayer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// CEF runs; pages may be opened.
    Hello {
        protocol: u32,
        cef: String,
        sandbox: bool,
    },
    Alive,
    /// The main page is being loaded, by whoever: a command, a link, a
    /// redirect of the page itself.
    Loading {
        page: Page,
    },
    /// The new page took the old one's place and goes on loading: what is
    /// painted from now on is its. Never told of Chromium's own error page.
    Committed {
        page: Page,
    },
    /// The main page is there. `status` is the server's answer (200, 404).
    Loaded {
        page: Page,
        status: i32,
    },
    /// The main page could not be loaded: Chromium's error code, and the
    /// server (`name:port`) it wanted, the last one of its redirects.
    LoadFailed {
        page: Page,
        code: i32,
        server: String,
    },
    /// A navigation of the main page brought no page (a download, an empty
    /// answer), and none was there before it.
    GivenUp {
        page: Page,
    },
    /// The page's process ended; the page shows nothing until a reload.
    Crashed {
        page: Page,
        code: i32,
    },
    /// CEF could not open the page at all.
    OpenFailed {
        page: Page,
    },
    Closed {
        page: Page,
    },
    Textures {
        page: Page,
        textures: Textures,
    },
    Picture {
        page: Page,
        picture: Picture,
    },
    /// The text that is marked in the page now, empty = none. A longer one than
    /// a message takes is `cut` to its start. Never logged.
    Marked {
        page: Page,
        text: String,
        cut: bool,
    },
    /// The page asks the person who looks at it, and waits for
    /// [`Command::Answer`]. `ask` counts the page's questions.
    Asked {
        page: Page,
        ask: u64,
        /// Whose question it is, for a person.
        server: String,
        question: Question,
    },
    /// The page took its question back.
    AskOver {
        page: Page,
        ask: u64,
    },
    /// Something the page asked for and did not get (camera, download, …).
    Refused {
        page: Page,
        what: String,
    },
    /// A line for SongPlayer's log. Never an address: it can hold a password.
    Problem {
        text: String,
    },
}

/// A block of a page's sound: 48 kHz stereo, interleaved.
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    pub page: Page,
    /// When CEF gave its first sample, on the PC's one counter, 100 ns.
    pub at_100ns: i64,
    pub samples: Vec<f32>,
}

/// One frame of the host.
#[derive(Debug, Clone, PartialEq)]
pub enum FromHost {
    Event(Event),
    Sound(Sound),
}

/// Why the pipe cannot be read on.
#[derive(Debug)]
pub enum WireError {
    /// The other side closed it, between two frames.
    End,
    Io(std::io::Error),
    /// A frame that this protocol does not have.
    Bad(String),
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::End => write!(f, "the pipe was closed"),
            Self::Io(e) => write!(f, "the pipe: {e}"),
            Self::Bad(why) => write!(f, "a wrong frame: {why}"),
        }
    }
}

fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.extend_from_slice(&(body.len() as u32 + 1).to_le_bytes());
    out.push(kind);
    out.extend_from_slice(body);
    out
}

fn json<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    let body = serde_json::to_vec(value).map_err(|e| format!("writing a message: {e}"))?;
    if body.len() > MAX_JSON {
        return Err(format!("a message of {} bytes", body.len()));
    }
    Ok(frame(KIND_JSON, &body))
}

impl Command {
    /// Its whole frame.
    pub fn frame(&self) -> Result<Vec<u8>, String> {
        json(self)
    }
}

impl Event {
    pub fn marked(page: Page, text: &str) -> Self {
        let (text, cut) = shorten(text, MAX_MARKED);
        let text = text.to_string();
        Self::Marked { page, text, cut }
    }

    /// Its whole frame.
    pub fn frame(&self) -> Result<Vec<u8>, String> {
        json(self)
    }
}

impl Sound {
    /// Its whole frame.
    pub fn frame(&self) -> Result<Vec<u8>, String> {
        sound_samples(self.samples.len()).map_err(|n| format!("a sound of {n} samples"))?;
        let mut body = Vec::with_capacity(SOUND_HEAD + self.samples.len() * 4);
        body.extend_from_slice(&self.page.id.to_le_bytes());
        body.extend_from_slice(&self.page.run.to_le_bytes());
        body.extend_from_slice(&self.at_100ns.to_le_bytes());
        for s in &self.samples {
            body.extend_from_slice(&s.to_le_bytes());
        }
        Ok(frame(KIND_SOUND, &body))
    }

    fn read(body: &[u8]) -> Result<Self, WireError> {
        let bad = || WireError::Bad(format!("a sound of {} bytes", body.len()));
        let (head, samples) = body.split_at_checked(SOUND_HEAD).ok_or_else(bad)?;
        let (head, _) = head.as_chunks::<8>();
        let (samples, rest) = samples.as_chunks::<4>();
        if !rest.is_empty() || sound_samples(samples.len()).is_err() {
            return Err(bad());
        }
        Ok(Self {
            page: Page {
                id: i64::from_le_bytes(head[0]),
                run: u64::from_le_bytes(head[1]),
            },
            at_100ns: i64::from_le_bytes(head[2]),
            samples: samples.iter().map(|s| f32::from_le_bytes(*s)).collect(),
        })
    }
}

/// Whole stereo frames, at least one and at most [`MAX_SOUND_FRAMES`].
fn sound_samples(n: usize) -> Result<(), usize> {
    if n.is_multiple_of(2) && (1..=MAX_SOUND_FRAMES).contains(&(n / 2)) {
        Ok(())
    } else {
        Err(n)
    }
}

/// The next frame's kind and body.
async fn next<R: AsyncRead + Unpin>(from: &mut R) -> Result<(u8, Vec<u8>), WireError> {
    let mut length = [0u8; 4];
    let first = from.read(&mut length[..1]).await.map_err(WireError::Io)?;
    if first == 0 {
        return Err(WireError::End);
    }
    from.read_exact(&mut length[1..])
        .await
        .map_err(WireError::Io)?;
    let kind = from.read_u8().await.map_err(WireError::Io)?;
    let most = match kind {
        KIND_JSON => MAX_JSON,
        KIND_SOUND => MAX_BODY,
        other => return Err(WireError::Bad(format!("the kind {other}"))),
    };
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length - 1 > most {
        return Err(WireError::Bad(format!("a length of {length}")));
    }
    let mut body = vec![0; length - 1];
    from.read_exact(&mut body).await.map_err(WireError::Io)?;
    Ok((kind, body))
}

fn message<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, WireError> {
    // serde's text can quote the value, and an address may hold a password.
    serde_json::from_slice(body)
        .map_err(|e| WireError::Bad(format!("a message, wrong at byte {}", e.column())))
}

/// SongPlayer reads the host.
pub async fn read_from_host<R: AsyncRead + Unpin>(from: &mut R) -> Result<FromHost, WireError> {
    let (kind, body) = next(from).await?;
    match kind {
        KIND_SOUND => Sound::read(&body).map(FromHost::Sound),
        _ => message(&body).map(FromHost::Event),
    }
}

/// The host reads SongPlayer, who sends no sound.
pub async fn read_command<R: AsyncRead + Unpin>(from: &mut R) -> Result<Command, WireError> {
    let (kind, body) = next(from).await?;
    if kind != KIND_JSON {
        return Err(WireError::Bad("a sound from SongPlayer".to_string()));
    }
    message(&body)
}

/// Write one whole frame.
pub async fn write<W: AsyncWrite + Unpin>(to: &mut W, frame: &[u8]) -> std::io::Result<()> {
    to.write_all(frame).await?;
    to.flush().await
}

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
