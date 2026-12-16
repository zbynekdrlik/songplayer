//! #360: the share's playout buffer — the notebook's PCM as it arrived, with
//! the capture stamp of each chunk, so the sound now leaving can be named by
//! its capture time (the picture is placed against it).
//!
//! The session (the WebSocket task) pushes, the share input thread takes one
//! block per boundary and converts it, both under its lock
//! (`ShareShared::playout`).
//! Interleaved stereo `f32` at the session's own rate.

use std::collections::VecDeque;

use sp_core::screen_share::AUDIO_CHANNELS;

/// The most a buffer holds, s: far past the servo's largest target (1.5 s),
/// so only a sender running ahead of real time for seconds reaches it; the
/// oldest frames go first then (counted in [`Playout::overflow_frames`]).
pub const PLAYOUT_MAX_S: u64 = 4;

/// The fade at each edge of filled silence, µs (5 ms): a fill must not cut
/// running sound hard, nor the sound after it start hard.
pub const EDGE_US: u64 = 5_000;

/// One chunk's first frame (its index since the session's start) and its
/// capture stamp, µs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Chunk {
    start: u64,
    ts_us: i64,
}

/// See the module doc.
#[derive(Debug)]
pub struct Playout {
    rate: u32,
    pcm: VecDeque<f32>,
    /// Frames pushed since the session's start.
    produced: u64,
    /// Frames taken (or skipped / dropped) since the session's start: the
    /// index of the buffer's first frame.
    consumed: u64,
    chunks: VecDeque<Chunk>,
    overflow: u64,
    /// The frames at the end that are filled silence (pushed by
    /// [`Playout::push_silence`] since the last sound).
    filled: u64,
    /// The sound before the fill as it was, its last [`EDGE_US`] faded out in
    /// the buffer: its first frame's index and the samples.
    edge: Option<(u64, Vec<f32>)>,
    /// Frames of the coming sound that still fade in, and the fade's length.
    fade_in: (usize, usize),
    epoch: u64,
    /// A fill came when the sound before it had (nearly) all been played.
    ran_out: bool,
}

impl Playout {
    /// An empty buffer at `rate` Hz.
    pub fn new(rate: u32) -> Self {
        Self {
            rate,
            pcm: VecDeque::new(),
            produced: 0,
            consumed: 0,
            chunks: VecDeque::new(),
            overflow: 0,
            filled: 0,
            edge: None,
            fade_in: (0, 0),
            epoch: 0,
            ran_out: false,
        }
    }

    /// An empty buffer marked `epoch` (one per session and sound rate, so a
    /// stage never plays another's sound).
    pub fn with_epoch(rate: u32, epoch: u64) -> Self {
        Self {
            epoch,
            ..Self::new(rate)
        }
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    fn edge_frames(&self) -> usize {
        (u64::from(self.rate) * EDGE_US / 1_000_000) as usize
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Frames buffered.
    pub fn frames(&self) -> usize {
        self.pcm.len() / AUDIO_CHANNELS
    }

    /// The depth, s.
    pub fn depth_s(&self) -> f64 {
        self.frames() as f64 / f64::from(self.rate)
    }

    /// Frames pushed since the session's start.
    pub fn produced(&self) -> u64 {
        self.produced
    }

    /// The index of the buffer's first frame since the session's start.
    pub fn consumed(&self) -> u64 {
        self.consumed
    }

    /// Frames dropped because the buffer was full.
    pub fn overflow_frames(&self) -> u64 {
        self.overflow
    }

    /// Append one chunk captured at `ts_us` (interleaved stereo; a trailing
    /// half frame is ignored). Over [`PLAYOUT_MAX_S`] the oldest frames go.
    pub fn push(&mut self, ts_us: i64, samples: &[f32]) {
        let frames = samples.len() / AUDIO_CHANNELS;
        if frames == 0 {
            return;
        }
        if self.filled > 0 {
            // Silence stays before this sound: it fades in.
            self.fade_in = (self.edge_frames(), self.edge_frames());
        }
        self.filled = 0;
        self.edge = None;
        let (mut left, len) = self.fade_in;
        let mut faded = Vec::new();
        for frame in samples.as_chunks::<AUDIO_CHANNELS>().0.iter().take(left) {
            let gain = (len - left) as f32 / len as f32;
            faded.extend(frame.iter().map(|x| x * gain));
            left -= 1;
        }
        self.fade_in = (left, len);
        let rest = &samples[faded.len()..frames * AUDIO_CHANNELS];
        self.append(ts_us, faded.iter().chain(rest).copied(), frames);
    }

    /// Append `frames` of silence the page filled in while the capture
    /// delivered nothing. The sound before it fades out (kept as it was, for
    /// a fill that is taken back).
    pub fn push_silence(&mut self, ts_us: i64, frames: usize) {
        if self.filled == 0 {
            let n = self.edge_frames().min(self.frames());
            // Too little left to fade: only the stage's held block still can.
            self.ran_out = n < self.edge_frames() && self.consumed > 0;
            let at = (self.frames() - n) * AUDIO_CHANNELS;
            self.edge = Some((
                self.produced - n as u64,
                self.pcm.range(at..).copied().collect(),
            ));
            for (i, x) in self.pcm.range_mut(at..).enumerate() {
                *x *= (n - 1 - i / AUDIO_CHANNELS) as f32 / n as f32;
            }
        }
        self.append(
            ts_us,
            std::iter::repeat_n(0.0, frames * AUDIO_CHANNELS),
            frames,
        );
        self.filled += frames as u64;
    }

    /// Sound between what is buffered and the next push was dropped (a
    /// splice, #364): the sound before fades out over [`EDGE_US`] and the
    /// next push fades in over it, as around a fill.
    pub fn splice(&mut self) {
        let n = self.edge_frames().min(self.frames());
        let at = (self.frames() - n) * AUDIO_CHANNELS;
        for (i, x) in self.pcm.range_mut(at..).enumerate() {
            *x *= (n - 1 - i / AUDIO_CHANNELS) as f32 / n as f32;
        }
        self.fade_in = (self.edge_frames(), self.edge_frames());
    }

    /// Whether a fill came too late to fade the sound before it out (asked
    /// once): the buffer ran out, and the block still held must fade.
    pub fn take_ran_out(&mut self) -> bool {
        std::mem::take(&mut self.ran_out)
    }

    /// Take back up to `frames` of the silence filled last: the sound was
    /// only late. Only silence still buffered can go; returns how many
    /// frames went.
    pub fn take_back(&mut self, frames: usize) -> usize {
        let n = frames.min(self.filled as usize).min(self.frames());
        self.pcm.truncate((self.frames() - n) * AUDIO_CHANNELS);
        self.filled -= n as u64;
        self.produced -= n as u64;
        while self.chunks.back().is_some_and(|c| c.start >= self.produced) {
            self.chunks.pop_back();
        }
        if self.filled == 0
            && let Some((start, sound)) = self.edge.take()
        {
            if start >= self.consumed {
                let at = (start - self.consumed) as usize * AUDIO_CHANNELS;
                for (x, was) in self.pcm.range_mut(at..).zip(sound) {
                    *x = was;
                }
                self.ran_out = false; // the sound goes on after all
            } else {
                // Its fade-out is already playing: the late sound fades in.
                self.fade_in = (self.edge_frames(), self.edge_frames());
            }
        }
        n
    }

    fn append(&mut self, ts_us: i64, samples: impl Iterator<Item = f32>, frames: usize) {
        self.chunks.push_back(Chunk {
            start: self.produced,
            ts_us,
        });
        self.pcm.extend(samples);
        self.produced += frames as u64;
        let max = (PLAYOUT_MAX_S * u64::from(self.rate)) as usize;
        let over = self.frames().saturating_sub(max);
        self.overflow += over as u64;
        self.skip(over);
    }

    /// Take `frames` frames (all buffered when fewer) into `out` (cleared
    /// first). Returns the frames taken.
    pub fn take(&mut self, frames: usize, out: &mut Vec<f32>) -> usize {
        out.clear();
        let n = frames.min(self.frames());
        out.extend(self.pcm.drain(..n * AUDIO_CHANNELS));
        self.advance(n);
        n
    }

    /// Drop `frames` frames (all buffered when fewer). Returns the frames
    /// dropped.
    pub fn skip(&mut self, frames: usize) -> usize {
        let n = frames.min(self.frames());
        self.pcm.drain(..n * AUDIO_CHANNELS);
        self.advance(n);
        n
    }

    /// The capture stamp of frame `pos` (an index since the session's
    /// start), µs: its chunk's stamp plus its offset in the chunk; `None`
    /// before the first chunk or for a frame not pushed yet. A frame already
    /// consumed is still named while its chunk is kept (one chunk before the
    /// buffer's first frame).
    pub fn ts_at(&self, pos: u64) -> Option<i64> {
        if pos >= self.produced {
            return None;
        }
        let i = self.chunks.partition_point(|c| c.start <= pos);
        let chunk = self.chunks.get(i.checked_sub(1)?)?;
        let offset = (pos - chunk.start) as i64;
        Some(chunk.ts_us + offset * 1_000_000 / i64::from(self.rate))
    }

    /// The buffer's first frame moved on by `n`: forget the chunks wholly
    /// before it, keeping the one it falls in plus the one before it (so a
    /// stamp a converter's delay back is still named).
    fn advance(&mut self, n: usize) {
        self.consumed += n as u64;
        while self.chunks.len() > 2 && self.chunks[2].start <= self.consumed {
            self.chunks.pop_front();
        }
    }
}

#[cfg(test)]
#[path = "playout_tests.rs"]
mod tests;
