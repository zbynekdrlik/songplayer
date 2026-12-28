//! #360: the share's pictures — the encoded access units as they arrived,
//! the few pictures decoded ahead, and which one a boundary shows
//! (ROZHODNUTÉ 7562879215 §4).
//!
//! - **Encoded queue:** the session pushes each access unit with its capture
//!   stamp. The decode thread takes them in order only while fewer than
//!   [`MAX_DECODED`] pictures wait, so at most a handful of 1080p NV12
//!   pictures are held, whatever the buffer's depth. The queue holds at most
//!   [`MAX_QUEUED_AUS`]; past it (a decoder that cannot keep up, or a long
//!   buffering) or [`MAX_QUEUED_BYTES`] everything queued is dropped and the queue waits for the
//!   next key unit (`dropped`). A delta unit before the first key unit is
//!   dropped too: it cannot be decoded. After a refused unit the decoder
//!   goes on, but only a key unit that decodes makes the picture whole again
//!   ([`VideoQueue::needs_key`], which the sharer reads).
//! - **Placement:** a boundary shows the newest decoded picture whose
//!   capture stamp is at most the stamp of the sound leaving now
//!   (`AudioStage`), the same capture clock; it holds the last one when the
//!   next is not due (a 30 fps share on the 30 fps grid, a slower one
//!   repeats). Of two due pictures the newer waits one boundary when it is
//!   just due ([`JUST_DUE_US`]): the phase between a share and the grid is
//!   chance, and where pictures come due right at the boundary their stamps'
//!   jitter put none in one boundary and two in the next, a stand and a skip
//!   (#364, 28.12.2026: 1366 of 1802 shown). With no sound (a window share) the play stamp is the arrival
//!   clock less the smallest arrival offset seen ([`ArrivalClock`]) less the
//!   target delay.

use std::collections::VecDeque;

use crate::playback::frame_buf::SharedFrame;

/// Pictures decoded ahead at most.
pub const MAX_DECODED: usize = 4;
/// Access units queued at most (10 s at 30 fps).
pub const MAX_QUEUED_AUS: usize = 300;
/// Bytes of access units queued at most (32 MiB: over 40 s of the page's
/// 6 Mb/s; a unit may be 4 MiB, so a count alone bounds nothing).
pub const MAX_QUEUED_BYTES: usize = 32 * 1024 * 1024;
/// A picture due for less than this is just due, µs: half a boundary, the
/// most jitter either way that a share on the grid's rate can carry.
pub const JUST_DUE_US: i64 = 16_667;
/// Pictures closer together than this come faster than the grid, µs: some
/// are dropped whatever is done, so the newest goes.
pub const PACED_GAP_US: i64 = 20_000;
/// The arrival clock's window, µs: the smallest offset of the last two
/// windows of this length is used.
pub const ARRIVAL_WINDOW_US: i64 = 5_000_000;

/// One access unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessUnit {
    pub key: bool,
    pub ts_us: i64,
    pub data: Vec<u8>,
}

/// One decoded picture (NV12, `width × height`).
#[derive(Clone)]
pub struct Picture {
    pub ts_us: i64,
    pub width: u32,
    pub height: u32,
    pub nv12: SharedFrame,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("ts_us", &self.ts_us)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

/// The encoded queue and the decoded pictures, behind one lock
/// (`ShareShared::video`).
#[derive(Debug, Default)]
pub struct VideoQueue {
    aus: VecDeque<AccessUnit>,
    pictures: VecDeque<Picture>,
    need_key: bool,
    /// A unit was refused since the last key unit that decoded.
    refused: bool,
    keys_done: u64,
    dropped: u64,
    received: u64,
    bytes: usize,
    /// The session these units and pictures are of.
    generation: u64,
}

impl VideoQueue {
    /// Session `generation`'s queue: it waits for a key unit.
    pub fn new(generation: u64) -> Self {
        Self {
            need_key: true,
            generation,
            ..Self::default()
        }
    }

    /// Queue `au` (see the module doc for what is dropped).
    pub fn push(&mut self, au: AccessUnit) {
        self.received += 1;
        if self.aus.len() >= MAX_QUEUED_AUS || self.bytes + au.data.len() > MAX_QUEUED_BYTES {
            self.dropped += self.aus.len() as u64;
            self.keys_done += self.aus.iter().filter(|au| au.key).count() as u64;
            self.aus.clear();
            self.bytes = 0;
            self.need_key = true;
        }
        if self.need_key && !au.key {
            self.dropped += 1;
            return;
        }
        self.need_key = false;
        self.bytes += au.data.len();
        self.aus.push_back(au);
    }

    /// The next unit to decode and its session, while fewer than
    /// [`MAX_DECODED`] pictures wait.
    pub fn next_to_decode(&mut self) -> Option<(u64, AccessUnit)> {
        if self.pictures.len() >= MAX_DECODED {
            return None;
        }
        let au = self.aus.pop_front()?;
        self.bytes -= au.data.len();
        Some((self.generation, au))
    }

    /// A decoded picture of session `generation` (in decode order). One of a
    /// session that ended while it was decoded is dropped (`false`): its
    /// stamp would hold the new session's pictures back.
    pub fn push_picture(&mut self, generation: u64, picture: Picture) -> bool {
        if generation != self.generation {
            return false;
        }
        self.pictures.push_back(picture);
        true
    }

    /// The newest picture captured at or before `play_ts_us`, taken out
    /// with every older one (`None`: none is due yet). One that came due only
    /// just now waits for the next boundary while the one before it was not
    /// shown (module doc, [`JUST_DUE_US`]).
    pub fn take_due(&mut self, play_ts_us: i64) -> Option<Picture> {
        let ts = |i: usize| self.pictures.get(i).map(|p| p.ts_us);
        let due = self
            .pictures
            .iter()
            .take_while(|p| p.ts_us <= play_ts_us)
            .count();
        let mut last = due.checked_sub(1)?;
        if let (Some(newest), Some(before)) = (ts(last), last.checked_sub(1).and_then(ts))
            && play_ts_us - newest < JUST_DUE_US
            && newest - before >= PACED_GAP_US
        {
            last -= 1;
        }
        self.pictures.drain(..=last).next_back()
    }

    /// Session `generation`'s unit went through the decoder: `ok`, or
    /// refused. A stale session's says nothing about this one.
    pub fn note_decoded(&mut self, generation: u64, key: bool, ok: bool) {
        if generation != self.generation {
            return;
        }
        if key {
            self.keys_done += 1;
            self.refused = false;
        }
        self.refused |= !ok;
    }

    /// The session these units and pictures are of.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// A unit of the stream was lost (or a new stream began): what follows
    /// refers to pictures this queue never got, so it waits for a key unit.
    pub fn gap(&mut self) {
        self.need_key = true;
    }

    /// Only a key unit makes the picture whole again.
    pub fn needs_key(&self) -> bool {
        self.need_key || self.refused
    }

    /// Key units decoded, refused or dropped.
    pub fn keys_done(&self) -> u64 {
        self.keys_done
    }

    /// Units dropped unread.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Units received.
    pub fn received(&self) -> u64 {
        self.received
    }

    /// Units waiting to be decoded.
    pub fn queued(&self) -> usize {
        self.aus.len()
    }

    /// Pictures decoded and not shown yet.
    pub fn decoded(&self) -> usize {
        self.pictures.len()
    }
}

/// The arrival clock of a share with no sound, and the floor of its sound's
/// stall gate (`audio_stage`): the smallest `arrival − capture` offset seen
/// over the last one or two [`ARRIVAL_WINDOW_US`] windows (the least
/// delayed units name the sender's clock; a stall's late ones never count;
/// the window lets a drift between the two clocks through).
#[derive(Debug, Default)]
pub struct ArrivalClock {
    window_start_us: Option<i64>,
    current: Option<i64>,
    previous: Option<i64>,
}

impl ArrivalClock {
    /// A unit captured at `ts_us` arrived at `arrival_us`: the offset in use
    /// now ([`ArrivalClock::offset_us`]).
    pub fn note(&mut self, arrival_us: i64, ts_us: i64) -> i64 {
        let start = *self.window_start_us.get_or_insert(arrival_us);
        if arrival_us - start >= ARRIVAL_WINDOW_US {
            self.previous = self.current;
            self.current = None;
            self.window_start_us = Some(arrival_us);
        }
        let offset = arrival_us - ts_us;
        let current = self.current.map_or(offset, |c| c.min(offset));
        self.current = Some(current);
        self.previous.map_or(current, |p| p.min(current))
    }

    /// The offset in use (`None` before the first unit).
    pub fn offset_us(&self) -> Option<i64> {
        match (self.current, self.previous) {
            (Some(c), Some(p)) => Some(c.min(p)),
            (c, p) => c.or(p),
        }
    }

    /// The capture stamp due at `now_us` with `delay_us` of buffering.
    pub fn play_ts_us(&self, now_us: i64, delay_us: i64) -> Option<i64> {
        self.offset_us().map(|o| now_us - o - delay_us)
    }
}

#[cfg(test)]
#[path = "video_tests.rs"]
mod tests;
