//! #378: the slideshow's crossfade from one presentation item into the next,
//! inside ONE source, through the machinery a 25 fps song's frame blend
//! already uses (#251): the pacer only decides it, `PacedSink::emit_blended`
//! carries both pictures, the `SP-program` canvas paints `Canvas::fade` and
//! `SP-program-MAX` its two quads. No new kernel, no new job kind.
//!
//! Across the item change the old picture never leaves the screen:
//!
//! 1. the item that ended by itself, or that a tap replaced, keeps its last
//!    picture as the BRIDGE ([`Pacer::bridge_to_next`]): the idle stretch
//!    before the next Play shows it, for at most [`BRIDGE_BOUNDARIES`] (then
//!    the black, as an end always showed), never the black flash of a song
//!    change;
//! 2. the next item's Play arms the CROSSFADE from a bridge still showing
//!    ([`Pacer::arm_crossfade`]; never a picture from before a black: a
//!    stop, the last item, a bridge that ran out): its pre-roll shows that
//!    picture while the decoder opens (the paced output's fills between the
//!    two scopes hold it already);
//! 3. each boundary of the new item's first `xfade_ms` goes out blended:
//!    the new picture, the old one over it at [`cross_weight_q8`] — 255 at
//!    the item's first boundary, falling with the BOUNDARY's time from it.
//!    Never the picture's own time: a photo imported before #378 is a 2 h
//!    file of one picture a SECOND, so a weight read from its pts would
//!    stand at 255 for a second and then cut (a new photo's held steps come
//!    at 30 fps, a video's pictures at its rate: the boundary serves all).
//!
//! #392: a picture of another size or stride crossfades too (the SNV walk
//! 15.12.2026: a 1920×1080 photo into a 1280×720 video cut to the video's
//! dark first picture): the blend carries the old picture's own layout
//! ([`FrameBlend`]), and the canvas and MAX each fit every side on its own.
//! A seek forgets both (the operator moved on); one
//! before the item's first picture keeps the old picture as its refill
//! (#391 review, `Pacer::anchor_seek`).

use super::{FillFrame, StandbyBlack};
use crate::playback::paced_producer::Held;
use crate::playback::pacer::{FrameBlend, PacedFrame, PacedSink, Pacer, ServiceOutcome};

/// How many boundaries the idle stretch after an item's end may still show
/// its last picture (1 s at 30 fps): the engine's next Play comes within
/// milliseconds; with none (the last item, no loop) the end goes black as
/// it always did.
pub const BRIDGE_BOUNDARIES: u32 = 30;

/// #392 gap 5: the bridge of an item whose end holds its last picture: it
/// never runs out (a Stop, a Play or a song forgets it).
pub const HELD_BRIDGE: u32 = u32::MAX;

/// The Q8 weight of the OLD picture over the new item's picture at a
/// boundary `into_100ns` after the item's first one, in a crossfade of
/// `fade_100ns`: 255 at (or before) its start, `256 − into · 256 / fade` on
/// the way, `None` once the fade is over (or with none).
pub fn cross_weight_q8(into_100ns: i64, fade_100ns: i64) -> Option<u32> {
    if fade_100ns <= 0 || into_100ns >= fade_100ns {
        return None;
    }
    let into = into_100ns.max(0) * 256 / fade_100ns;
    u32::try_from((256 - into).clamp(1, 255)).ok()
}

/// The crossfade armed for the item that plays now.
#[derive(Clone, Debug)]
pub(in crate::playback) struct Crossfade {
    from: FillFrame,
    fade_100ns: i64,
    /// The boundary the item's first picture went out on (set by it).
    start_100ns: Option<i64>,
}

/// #391 review: how a paced scope of the pipeline ended, for the picture
/// kept up across the switch (`pipeline.rs` calls [`Pacer::end_scope`] once
/// per scope, so the decision lives here, tested).
#[derive(Clone, Copy, Debug)]
pub enum ScopeEnd<'a> {
    /// The part that played ended by itself.
    Ended(&'a sp_core::presentation_trim::Part),
    /// A Play replaced it; the NEXT part.
    Replaced(&'a sp_core::presentation_trim::Part),
    /// A Stop (the idle one too), or the decode failed: black.
    Stopped,
}

/// The ended item's last picture, held into the next item's crossfade.
#[derive(Clone, Debug)]
pub(in crate::playback) struct Bridge {
    picture: FillFrame,
    left: u32,
}

/// The picture the pre-roll holds while the item of `cross` opens: its
/// old picture, else `None` (the black).
pub(super) fn from_picture(cross: Option<&Crossfade>) -> Option<FillFrame> {
    cross.map(|c| c.from.clone())
}

fn still_of(frame: &PacedFrame) -> FillFrame {
    FillFrame {
        width: frame.width,
        height: frame.height,
        stride: frame.stride,
        video: frame.video.clone(),
    }
}

impl Pacer {
    /// #378: an item that ended by itself, or one a tap replaced: keep the
    /// picture on the wall up into the next item ([`BRIDGE_BOUNDARIES`] at
    /// most). That is the item's last picture; with none of it shown yet
    /// (#391 review: a second tap while the first item still opened, or
    /// right after a seek) the picture its pre-roll held (the crossfade's),
    /// else a seek's held one. With none of them, or no fill yet, there is
    /// nothing to keep.
    pub fn bridge_to_next(&mut self) {
        let shown = self.last_frame.as_ref().map(still_of);
        let Some(fill) = self.standby_fill.as_mut() else {
            return;
        };
        let picture = shown
            .or_else(|| from_picture(fill.cross.as_ref()))
            .or_else(|| fill.hold.clone());
        if let Some(picture) = picture {
            fill.bridge = Some(Bridge {
                picture,
                left: BRIDGE_BOUNDARIES,
            });
        }
    }

    /// One idle boundary (`run_idle_wait`): the bridge's picture while it
    /// lasts, else `black`.
    pub fn service_idle<S: PacedSink>(
        &mut self,
        black: StandbyBlack<'_>,
        sink: &mut S,
    ) -> ServiceOutcome {
        let bridge = self.standby_fill.as_ref().and_then(|f| f.bridge.clone());
        let Some(bridge) = bridge.filter(|b| b.left > 0) else {
            // #391 review: a bridge that ran out lets its picture go.
            if let Some(fill) = self.standby_fill.as_mut() {
                fill.bridge = None;
            }
            return self.service_standby(black.standby(), sink);
        };
        let outcome = self.service_standby(bridge.picture.view().standby(), sink);
        if !matches!(outcome, ServiceOutcome::Wait { .. })
            && let Some(b) = self.standby_fill.as_mut().and_then(|f| f.bridge.as_mut())
        {
            b.left = b.left.saturating_sub(1);
        }
        outcome
    }

    /// #378: the item about to play crossfades in over `fade_ms` from the
    /// picture before it: the bridge, while it still shows (an item that
    /// ended by itself, or one a tap replaced, `pipeline.rs`). Nothing else:
    /// after a stop, a last item with no loop or a bridge that ran out the
    /// wall shows black, and an old picture must never come back on it.
    /// Called before its pre-roll. #391: a fade of 0 (a hand switch with the
    /// slideshow off) still holds the bridge through the pre-roll and CUTS at
    /// the new item's first picture (`cross_weight_q8(_, 0)` is `None`), never
    /// the pre-roll's black between two photos; a song keeps no bridge
    /// (`Part::bridges_a_switch`), so its change stays black.
    pub fn arm_crossfade(&mut self, fade_ms: u64) {
        let Some(fill) = self.standby_fill.as_mut() else {
            return;
        };
        let bridge = fill.bridge.take().filter(|b| b.left > 0);
        let fade_100ns = i64::try_from(fade_ms.saturating_mul(10_000)).unwrap_or(i64::MAX);
        fill.cross = bridge.map(|b| Crossfade {
            from: b.picture,
            fade_100ns,
            start_100ns: None,
        });
    }

    /// #391 review: the switch into `part`: a presentation item takes the
    /// picture before it ([`arm_crossfade`](Pacer::arm_crossfade), a cut
    /// at fade 0); a song keeps its black pre-roll and forgets any bridge.
    ///
    /// #392: returns how long the item fades in FROM BLACK: its transition
    /// when nothing is kept up to crossfade from (the wall shows black: a
    /// stop, a bridge that ran out, the pipeline's first Play), else 0 (a
    /// crossfade from the picture, a cut, a song). The producer darkens the
    /// item's first pictures by it (`DecodeProducer::fading_in_from_black`),
    /// so a program transition's Mix, MAX and `SP-program` all show the
    /// same fade; the pre-roll shows the black.
    pub fn arm_switch(&mut self, part: &sp_core::presentation_trim::Part) -> u64 {
        if !part.bridges_a_switch() {
            self.forget_switch();
            return 0;
        }
        self.arm_crossfade(part.xfade_ms);
        let from_picture = self
            .standby_fill
            .as_ref()
            .is_some_and(|fill| fill.cross.is_some());
        if from_picture { 0 } else { part.xfade_ms }
    }

    /// #415: the picture the item about to play crossfades from (armed by
    /// [`arm_switch`](Pacer::arm_switch)): a web page that is not there yet
    /// keeps it up.
    pub fn kept_picture(&self) -> Option<Held> {
        let from = from_picture(self.standby_fill.as_ref()?.cross.as_ref())?;
        Some(Held {
            width: from.width,
            height: from.height,
            stride: from.stride,
            video: from.video,
        })
    }

    /// #391 review: the picture across a scope's end: an item that ended,
    /// or a Play of an item, keeps the picture on the wall
    /// ([`bridge_to_next`](Pacer::bridge_to_next)); a Stop or a failed
    /// decode forgets it ([`forget_switch`](Pacer::forget_switch)).
    pub fn end_scope(&mut self, end: ScopeEnd<'_>) {
        match end {
            ScopeEnd::Ended(part) | ScopeEnd::Replaced(part) => {
                if part.bridges_a_switch() {
                    self.bridge_to_next();
                }
            }
            ScopeEnd::Stopped => self.forget_switch(),
        }
        // #392 gap 5: an item that ended holding its last picture keeps it
        // up until the next Play or a Stop (the engine pauses it).
        if let ScopeEnd::Ended(part) = end
            && part.hold_end
            && let Some(bridge) = self.standby_fill.as_mut().and_then(|f| f.bridge.as_mut())
        {
            bridge.left = HELD_BRIDGE;
        }
    }

    /// #391 review: forget the picture kept up for a next item (a Stop, a
    /// failed open): the wall goes black at once, and neither the bridge nor
    /// the crossfade holds it (a GPU ring slot) any more.
    pub fn forget_switch(&mut self) {
        if let Some(fill) = self.standby_fill.as_mut() {
            fill.bridge = None;
            fill.cross = None;
        }
    }

    /// The old picture over the new item's picture on `boundary_100ns`
    /// while its crossfade runs (the shown one blended toward it): `None` with none
    /// armed, or past its fade; the old picture keeps its own layout. The
    /// first boundary that asks is the fade's start; once the fade is over
    /// the old picture is let go (a GPU ring slot, a pooled buffer).
    pub(in crate::playback) fn cross_blend(&mut self, boundary_100ns: i64) -> Option<FrameBlend> {
        let cross = self.standby_fill.as_mut()?.cross.as_mut()?;
        let from = &cross.from;
        let start = *cross.start_100ns.get_or_insert(boundary_100ns);
        let into = boundary_100ns.saturating_sub(start);
        let Some(weight_q8) = cross_weight_q8(into, cross.fade_100ns) else {
            if let Some(fill) = self.standby_fill.as_mut() {
                fill.cross = None;
            }
            return None;
        };
        let blend = FrameBlend {
            video: from.video.clone(),
            weight_q8,
            width: from.width,
            height: from.height,
            stride: from.stride,
        };
        if let Some(fill) = self.standby_fill.as_mut() {
            fill.crossfaded = fill.crossfaded.saturating_add(1);
        }
        Some(blend)
    }

    /// #378: boundaries blended under a crossfade so far (`PacingStats`).
    pub(in crate::playback) fn crossfaded(&self) -> u64 {
        self.standby_fill.as_ref().map_or(0, |f| f.crossfaded)
    }
}

#[cfg(test)]
#[path = "pacer_crossfade_tests.rs"]
mod tests;
