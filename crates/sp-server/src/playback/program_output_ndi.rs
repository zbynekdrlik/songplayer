//! #279 P1b + P5: the video side of NDI `SP-program`: every boundary's
//! picture is the compositor's readback, ONE boundary late — the delay line
//! of the `SP-program` sender (an impl split of [`ProgramOutput`], a child
//! module of `program_output.rs`). Design: #279 comments 6218637444 and
//! 8142563232; plan `docs/superpowers/plans/2026-10-16-gpu-video-path.md`
//! §5.6.
//!
//! `serve` is the audio side (`AudioSide::process`: the crossfade, the
//! limiter, the outputs' feed; #289 step 2: on the `program-audio` thread,
//! the limited block taken from the line) → `offer_max` (b) → the quiet
//! wait → [`ProgramOutput::submit_ndi`]:
//!
//! - The pair HELD at b − 1 goes out now, with its audio after the limiter
//!   (moved in, no copy; the standby silence for a standby pair), its
//!   stamps, its item frame (the #228 burn) and its picture: the
//!   compositor's UYVA readback of b − 1 (`ndi_feed.rs`), 1920×1080, stride
//!   `width · 2`. A fade's audio is crossfaded by the audio side, its
//!   picture is the compositor's fade. Then b's pair is held. The first
//!   boundary only holds.
//! - A picture that did not come (the worker late, a coalesce, a failed
//!   compose), or is not whole UYVA, repeats the last one sent
//!   (`ndi.repeats`), the constant opaque UYVA black before any: never a
//!   wait, and the audio always goes out.
//! - No picture for more than `NDI_FEED_STALE_SLOTS` boundaries (no
//!   compositor, a lost device, a readback that only ever comes late): NDI
//!   stands on its last picture (#425). One WARN, rate-limited (a
//!   `StateLog`), an INFO when it comes back, and `degraded_reason` on
//!   `GET /api/v1/program` (`READBACK_STALE_REASON`).
//!
//! So picture and audio move together, the stamps are b − 1's, and the
//! delay is a constant slot (camera-box's receivers latch their FIFO depth
//! from the arrival lag). `health.timing.submit_us` is the NDI submit alone,
//! and the trace's `wire_100ns` names the stamp that went out.
//!
//! #407: while the in-memory alpha switch is off (`ProgramItem::ndi_alpha`,
//! a measurement of what the alpha costs on the wire) the same UYVA buffer
//! goes out as UYVY: NDI reads its first plane, the alpha plane after it is
//! never read ([`wire_format`]).
//!
//! The #228 burn ([`ProgramOutput::burn`]) is painted into a copy of the
//! readback (`program_burn::burned_uyva`).

use sp_gpu::FHD_TARGET;
use sp_ndi::{AudioFrame, NdiBackend, PixelFormat};
use tracing::{info, warn};

use super::{PROGRAM_STANDBY_H, PROGRAM_STANDBY_W, Pair, ProgramOutput};
use crate::playback::frame_buf::SharedFrame;
use crate::playback::ndi_feed::{BlackUyva, NDI_STALE_LOG_EVERY_100NS, uyva_len};
use crate::playback::program_burn;
use crate::playback::program_item::{ItemFrame, ProgramItem};
use crate::playback::stat_window::StateLog;

// The compositor reads back its primary target, the FHD program: the size
// `SP-program` always is (#223).
const _: () =
    assert!(PROGRAM_STANDBY_W == FHD_TARGET.width && PROGRAM_STANDBY_H == FHD_TARGET.height);

/// A boundary's pair, held for the next boundary's NDI submit.
struct Held {
    stamp_100ns: i64,
    /// Its audio after the limiter, moved in (`None`: the standby silence).
    audio: Option<Vec<AudioFrame>>,
    audio_tc_100ns: i64,
    /// The item frame it shows (#228: its burn).
    shown: Option<ItemFrame>,
    /// A window boundary: it joins the run of mixed boundaries when it goes
    /// out.
    mixed: bool,
}

impl Held {
    /// `pair`, served on `stamp_100ns`: a forwarded pair keeps its audio
    /// stamp; what the program makes itself (a standby pair, a mixed block)
    /// is stamped on its boundary (#224).
    fn of(pair: Pair, stamp_100ns: i64, shown: Option<ItemFrame>) -> Self {
        let (audio, audio_tc_100ns, mixed) = match pair {
            Pair::Source(job) => (Some(job.audio), job.audio_tc_100ns, false),
            Pair::Standby => (None, stamp_100ns, false),
            Pair::Mix { audio, .. } => (Some(audio), stamp_100ns, true),
        };
        Self {
            stamp_100ns,
            audio,
            audio_tc_100ns,
            shown,
            mixed,
        }
    }
}

/// The delay line's state.
#[derive(Default)]
pub(super) struct NdiLine {
    /// The pair held for the next boundary.
    held: Option<Held>,
    /// The last read-back picture sent: what a missing one repeats.
    last: Option<SharedFrame>,
    /// The constant opaque UYVA black, sent before any picture came.
    black: BlackUyva,
    /// What the log last said of the readback (stale or not), rate-limited.
    stale_log: StateLog<bool>,
}

/// #407: the FourCC NDI `SP-program` goes out as: UYVA (#388), or UYVY
/// while `item`'s alpha switch is off. No item record (the unit tests'
/// outputs) = UYVA.
fn wire_format(item: Option<&ProgramItem>) -> PixelFormat {
    match item {
        Some(item) if !item.ndi_alpha() => PixelFormat::Uyvy,
        _ => PixelFormat::Uyva,
    }
}

impl<B: NdiBackend> ProgramOutput<B> {
    /// The video side of the boundary on `stamp_100ns` (VBAN and MAX
    /// already have it): the pair held at the boundary before goes out with
    /// its read-back picture, `pair` is held in its place. Returns when the
    /// submit started (read off `now`) and the stamp NDI got (`stamp_100ns`
    /// itself when nothing went out).
    pub(super) fn submit_ndi(
        &mut self,
        pair: Pair,
        stamp_100ns: i64,
        shown: Option<ItemFrame>,
        now: &impl Fn() -> i64,
    ) -> (i64, i64) {
        let start = now();
        let next = Held::of(pair, stamp_100ns, shown);
        let (sent, repeated) = match self.ndi.held.replace(next) {
            Some(held) => (held.stamp_100ns, self.send_held(held)),
            None => (stamp_100ns, false),
        };
        let stale = self.max.ndi.record_boundary(stamp_100ns, repeated);
        let line = self
            .ndi
            .stale_log
            .observe(stamp_100ns, NDI_STALE_LOG_EVERY_100NS, stale);
        log_stale(stale, line);
        (start, sent)
    }

    /// Boundary `stamp_100ns`'s read-back picture, taken from the feed
    /// (every older one goes with it), when it came whole.
    fn take_whole(&self, stamp_100ns: i64) -> Option<SharedFrame> {
        let whole = uyva_len(self.width, self.height);
        let picture = self.max.ndi.take(stamp_100ns)?;
        (picture.len() >= whole).then_some(picture)
    }

    /// Send `held` (the boundary before's pair) with its read-back picture
    /// when it came whole, else the last one sent (the black before any);
    /// whether it repeated.
    fn send_held(&mut self, held: Held) -> bool {
        let read = self.take_whole(held.stamp_100ns);
        let repeated = read.is_none();
        if read.is_some() {
            self.ndi.last = read;
        }
        let video = match &self.ndi.last {
            Some(last) => last.clone(),
            None => self.ndi.black.get(self.width, self.height),
        };
        let video = self.burn(video, held.shown);
        if held.mixed {
            self.mix_run.boundaries += 1;
        }
        let audio = held.audio.as_deref().unwrap_or(&self.silence[..]);
        self.submitter.submit_frame_at_boundary_owned(
            self.width,
            self.height,
            self.width * 2,
            video,
            audio,
            held.stamp_100ns,
            held.audio_tc_100ns,
            wire_format(self.item.as_deref()),
        );
        repeated
    }

    /// Send the pair held now, as the next boundary's submit does: the tests
    /// that follow the bus or the audio read each boundary right after its
    /// submit (the delay line itself: `program_output_tests_ndi.rs`).
    #[cfg(test)]
    pub(crate) fn send_held_now(&mut self) {
        if let Some(held) = self.ndi.held.take() {
            self.send_held(held);
        }
    }

    /// The picture NDI got last (the async holdover the SDK points at): the
    /// tests' view of the wire, from any module.
    #[cfg(test)]
    pub(crate) fn wire_frame(&self) -> Option<&SharedFrame> {
        self.submitter.held_frame()
    }

    /// #228: `video` with the 911014 burn of the item frame it `shown`s,
    /// painted into a copy while the switch is on (its square opaque, #388);
    /// else `video` itself. Counts every boundary that went out burned.
    fn burn(&self, video: SharedFrame, shown: Option<ItemFrame>) -> SharedFrame {
        let Some(item) = self.item.as_ref().filter(|item| item.burn_on()) else {
            return video;
        };
        let Some(shown) = shown else {
            return video;
        };
        let gen_ts_ns = shown.wire_100ns * 100;
        match program_burn::burned_uyva(&video, self.width, self.height, shown.frame, gen_ts_ns) {
            Some(burned) => {
                item.count_burned();
                burned
            }
            None => video,
        }
    }
}

/// The line of a readback that went stale or came back (`line`: the
/// boundaries the rate limit held back before it). The decision is
/// `StateLog`'s and `ndi_feed::readback_stale`'s, tested; logging only.
#[cfg_attr(test, mutants::skip)]
fn log_stale(stale: bool, line: Option<u64>) {
    match line {
        Some(held_back) if stale => warn!(
            held_back,
            "program output: no picture comes back from the graphics card - NDI SP-program stands on its last one"
        ),
        Some(held_back) => info!(
            held_back,
            "program output: NDI SP-program no longer stands on its last picture"
        ),
        None => {}
    }
}
