//! #279 P2: a boundary's picture, in CPU memory or in VRAM.
//!
//! Every decoded picture used to be a CPU [`SharedFrame`] from the reader
//! to the end. The GPU-resident path (epic #279, plan §5.4; the P2 design
//! comment 6237269720) keeps a hardware-decoded picture in a ring slot of
//! its pipeline ([`GpuFrame`], from P3a), so the pacer, the handoff, the
//! program bus, MAX's queue and the held tails carry a [`Picture`]: either
//! kind, shared by `Arc` (a clone is a refcount bump, never a pixel copy).
//! They only clone it, compare it ([`Picture::ptr_eq`]) and drop it; MAX
//! draws either kind (`MaxPicture::side`: an upload, or the slot sampled in
//! place).
//!
//! The preview is the one consumer that reads a picture's bytes on the CPU.
//! Of a ring frame it reads the small picture the card makes for it (#279
//! P3b, `paced_producer.rs`), darkened by the frame's own fade (P5,
//! `GpuFrame::gain_q8`); one that was asked for and cannot be read is
//! a MISS ([`PreviewMisses`]): counted, WARNed at most once a minute with
//! the count, and no picture is offered, its audio still is.

use std::fmt;

use sp_gpu::GpuFrame;
use tracing::warn;

use crate::playback::fleet_shift;
use crate::playback::frame_buf::SharedFrame;
use crate::playback::stat_window::WarnLimiter;

/// The preview's misses are WARNed at most once per this (100 ns of the
/// timeline: a minute).
pub const PREVIEW_MISS_WARN_EVERY_100NS: i64 = 600_000_000;

/// One boundary's picture: NV12 bytes in CPU memory, or a decoded picture
/// in a ring slot on the GPU.
#[derive(Clone)]
pub enum Picture {
    /// NV12 in CPU memory (a software decode, the screen share, a standby
    /// black), shared by `Arc` and recycled to the frame pool on its last
    /// drop.
    Cpu(SharedFrame),
    /// A decoded picture in a pipeline's ring slot (#279 P3a), shared by
    /// `Arc`; its last drop frees the slot.
    Gpu(GpuFrame),
}

impl Picture {
    /// The CPU picture's bytes; `None` for a GPU picture.
    pub fn cpu(&self) -> Option<&SharedFrame> {
        match self {
            Picture::Cpu(frame) => Some(frame),
            Picture::Gpu(_) => None,
        }
    }

    /// The ring frame; `None` for a CPU picture.
    pub fn gpu(&self) -> Option<&GpuFrame> {
        match self {
            Picture::Cpu(_) => None,
            Picture::Gpu(frame) => Some(frame),
        }
    }

    /// The CPU picture's bytes, for a test that built one (a GPU picture
    /// there is the test's own bug).
    #[cfg(test)]
    pub(crate) fn expect_cpu(&self) -> &SharedFrame {
        self.cpu()
            .expect("the test built a CPU picture (Picture::Cpu)")
    }

    /// The bytes it holds in CPU memory: a CPU picture's length, 0 for a
    /// GPU one (it holds none; a byte-size check refuses it).
    pub fn len(&self) -> usize {
        self.cpu().map_or(0, |frame| frame.len())
    }

    /// Whether it holds no bytes in CPU memory.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether `other` is the SAME picture: a clone of the same CPU
    /// allocation, or of the same ring frame (an `Arc` identity, never a
    /// byte comparison).
    pub fn ptr_eq(&self, other: &Picture) -> bool {
        match (self, other) {
            (Picture::Cpu(a), Picture::Cpu(b)) => a.ptr_eq(b),
            (Picture::Gpu(a), Picture::Gpu(b)) => a.ptr_eq(b),
            _ => false,
        }
    }
}

impl From<SharedFrame> for Picture {
    fn from(frame: SharedFrame) -> Self {
        Picture::Cpu(frame)
    }
}

impl From<GpuFrame> for Picture {
    fn from(frame: GpuFrame) -> Self {
        Picture::Gpu(frame)
    }
}

/// The kind and size, never the pixels (`PacedFrame` and `SubmitJob`
/// print through it).
impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Picture::Cpu(frame) => f.debug_tuple("Cpu").field(frame).finish(),
            Picture::Gpu(frame) => f.debug_tuple("Gpu").field(frame).finish(),
        }
    }
}

/// The preview's misses: the GPU pictures it could not read.
#[derive(Debug)]
pub struct PreviewMisses {
    count: u64,
    warn: WarnLimiter,
    /// The timeline the WARN's rate limit reads
    /// (`fleet_shift::timeline_now_100ns`).
    clock: fn() -> i64,
}

impl Default for PreviewMisses {
    fn default() -> Self {
        Self {
            count: 0,
            warn: WarnLimiter::default(),
            clock: fleet_shift::timeline_now_100ns,
        }
    }
}

impl PreviewMisses {
    /// [`note`](Self::note) at the timeline's now (the misses' clock).
    pub fn note_now(&mut self, frame: &GpuFrame) -> bool {
        let now_100ns = (self.clock)();
        self.note(frame, now_100ns)
    }

    /// The preview could not read `frame` at `at_100ns` (the timeline):
    /// counted; a WARN at most once per [`PREVIEW_MISS_WARN_EVERY_100NS`],
    /// with the misses held back since and the total (never a per-boundary
    /// flood, never silent for long). Whether it was WARNed.
    pub fn note(&mut self, frame: &GpuFrame, at_100ns: i64) -> bool {
        self.count += 1;
        let Some(held_back) = self.warn.admit(at_100ns, PREVIEW_MISS_WARN_EVERY_100NS) else {
            return false;
        };
        warn!(
            frame = ?frame,
            held_back,
            total = self.count,
            "preview: a picture's small one could not be read - no picture offered, its audio kept"
        );
        true
    }

    /// How many GPU pictures the preview missed.
    pub fn count(&self) -> u64 {
        self.count
    }
}

#[cfg(test)]
#[path = "picture_tests.rs"]
mod tests;
