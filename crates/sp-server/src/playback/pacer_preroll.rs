//! The paced song-start pre-roll (#147 song-start hole, ROZHODNUTÉ comment
//! 5842127369).
//!
//! When a song starts (idle→play, stop→play, song end→next song), the decoder
//! still has to open and decode its first frame. The pipeline used to block on
//! that with no boundary serviced, then `anchor()` the song's grid. The receiver
//! saw a hole of (open + first decode) at every song start. The sender contract
//! forbids a hole, and a hole at a song start is exactly what triggers the
//! receiver re-measure this ticket removes.
//!
//! [`Pacer::preroll`] keeps servicing every boundary with the standby pair (the
//! idle black + one silent block, the SAME path as any boundary) until the
//! caller's readiness `poll` reports the song can start. Only then does it
//! anchor, so the song's first frame is due on the very next boundary.
//! [`PrerollGate`] is the pure readiness decision the paced pipeline polls:
//! the decoder opened (or failed to) AND its first frame is buffered.
//!
//! The pre-roll's black also becomes the pacer's STANDBY FILL: any later
//! boundary with nothing of the song to show (a first frame whose pts lands
//! after the anchor, a pause before the first frame, an empty file) still
//! carries the black + silence pair instead of a hole (`Pacer::fill_starved`).
//! A same-song seek refill holds the last pre-seek picture instead
//! ([`Pacer::anchor_seek`]), so a seek never flashes black.
//!
//! A child of `pacer.rs` (1000-line cap), like `pacer_prepare.rs`.

use sp_core::genlock::strict_next_boundary_100ns;

use super::{PacedFrame, PacedSink, Pacer, ServiceOutcome, Standby};
use crate::playback::pacing_stats::PrerollCounts;
use crate::playback::picture::Picture;

/// A standby picture by reference: the idle / pre-roll black (or a held
/// frame), an NV12 frame of `width`×`height` (stride `stride`), submitted by
/// shared reference every boundary.
#[derive(Clone, Copy)]
pub struct StandbyBlack<'a> {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub video: &'a Picture,
}

/// An owned standby picture (an `Arc` clone, no pixel copy): the pre-roll's
/// black, or the last pre-seek frame a seek refill holds (#147).
#[derive(Clone, Debug)]
pub(super) struct FillFrame {
    width: u32,
    height: u32,
    stride: u32,
    video: Picture,
}

impl FillFrame {
    /// This picture as a borrowed [`StandbyBlack`] for the standby pair.
    fn view(&self) -> StandbyBlack<'_> {
        StandbyBlack {
            width: self.width,
            height: self.height,
            stride: self.stride,
            video: &self.video,
        }
    }
}

impl From<StandbyBlack<'_>> for FillFrame {
    fn from(black: StandbyBlack<'_>) -> Self {
        Self {
            width: black.width,
            height: black.height,
            stride: black.stride,
            video: black.video.clone(),
        }
    }
}

/// The pacer's fill for starved boundaries (#147): the pre-roll's black, and
/// after a same-song seek the last pre-seek picture (`hold`), which the refill
/// shows instead of flashing black. A new song's pre-roll drops the hold.
#[derive(Clone, Debug)]
pub(super) struct StandbyFill {
    black: FillFrame,
    hold: Option<FillFrame>,
    /// #378: the crossfade of the item playing now, from the picture before.
    cross: Option<crossfade::Crossfade>,
    /// #378: the last item's picture, kept up until the next one's Play.
    bridge: Option<crossfade::Bridge>,
    /// #378: boundaries blended under a crossfade, since the pipeline began.
    crossfaded: u64,
    /// #391: what the pre-rolls' boundaries showed, since the pipeline began.
    preroll: PrerollCounts,
}

impl<'a> StandbyBlack<'a> {
    /// This black as an idle [`Standby::Black`] boundary.
    pub fn standby(self) -> Standby<'a> {
        Standby::Black {
            width: self.width,
            height: self.height,
            stride: self.stride,
            video: self.video,
        }
    }
}

impl Pacer {
    /// Fill every grid boundary with the standby pair (`black` + one silent
    /// block, via [`service_standby`](Pacer::service_standby) into `sink`)
    /// until `poll` returns `Some`, then [`anchor`](Pacer::anchor) the song's
    /// grid and return that value (#147 song-start hole).
    ///
    /// `poll` is asked once per slot, right before the wait to the next
    /// boundary. A song that is ready anchors ON the boundary that wait was for
    /// (never on a re-read clock, so a preemption between the poll and the
    /// anchor cannot skip it): a pts-0 first frame lands there, and no boundary
    /// is skipped or doubled. `black` also becomes the pacer's standby fill
    /// (`fill_starved`). `wait(pacer, until)` sleeps to a
    /// boundary (production: `pipeline_paced::sleep_to_boundary`; tests: set
    /// the fake clock).
    pub fn preroll<S, P, W, T>(
        &mut self,
        black: StandbyBlack<'_>,
        sink: &mut S,
        mut poll: P,
        mut wait: W,
    ) -> T
    where
        S: PacedSink,
        P: FnMut() -> Option<T>,
        W: FnMut(&Pacer, i64),
    {
        // #378: an item crossfading in holds the picture before it while it
        // opens, never the black.
        let cross = self.standby_fill.as_mut().and_then(|f| f.cross.take());
        let crossfaded = self.crossfaded();
        let preroll = self.preroll_counts();
        let held = crossfade::from_picture(cross.as_ref());
        self.standby_fill = Some(StandbyFill {
            black: FillFrame::from(black),
            hold: None,
            cross,
            bridge: None,
            crossfaded,
            preroll,
        });
        let picture = held.as_ref().map_or(black, FillFrame::view);
        loop {
            let step = self.service_standby(picture.standby(), &mut *sink);
            let ServiceOutcome::Wait { until_100ns } = step else {
                // A boundary was just filled; the next step waits for the next.
                self.count_preroll(held.is_some());
                self.tick_wall();
                continue;
            };
            if let Some(ready) = poll() {
                self.anchor_at(until_100ns);
                return ready;
            }
            wait(&*self, until_100ns);
        }
    }

    /// #391: what the pre-rolls' boundaries showed so far (`PacingStats`).
    pub(in crate::playback) fn preroll_counts(&self) -> PrerollCounts {
        self.standby_fill
            .as_ref()
            .map_or_else(PrerollCounts::default, |f| f.preroll)
    }

    /// #391: one pre-roll boundary filled, holding the picture before it or
    /// the black.
    fn count_preroll(&mut self, held: bool) {
        if let Some(fill) = self.standby_fill.as_mut() {
            if held {
                fill.preroll.held += 1;
            } else {
                fill.preroll.black += 1;
            }
        }
    }

    /// Continue the grid right after the paced output's last serviced stamp
    /// `last_serviced_100ns` (#147, design record 5845527884, Approach 1 (a)):
    /// the next boundary this pacer latches is exactly one slot after it, so
    /// the stamps stay contiguous across a song change, a stop or an idle
    /// stretch while the pipeline-lifetime submit consumer filled the gap. A
    /// boundary the clock already passed is a normal catch-up (> 8 slots
    /// behind resyncs, the WARN path). Genlock off: there is no grid.
    pub fn continue_grid_after(&mut self, last_serviced_100ns: i64) {
        if self.interval_100ns == 0 {
            return;
        }
        self.next_boundary_100ns = strict_next_boundary_100ns(last_serviced_100ns, self.grid_fps);
    }

    /// Re-anchor for a same-song SEEK (#147): like [`anchor`](Pacer::anchor),
    /// but the refill boundaries (nothing decoded at the new position yet) hold
    /// the last pre-seek picture with the standby silence, instead of flashing
    /// the pre-roll's black. A repeated seek before any new frame keeps the
    /// earlier hold. Without a fill (no pre-roll ran) it is a plain `anchor`.
    /// #150: the seek is counted once its first fresh frame goes out
    /// ([`count_settled_seek`](Pacer::count_settled_seek)).
    ///
    /// #392: the new grid starts on the first boundary NOT yet serviced,
    /// by the scheduler's own latch (the pending boundary stands; init or a
    /// backward step re-latch strictly after now). The paused emit loop
    /// reads a seek right after its wait, that boundary due and not
    /// serviced: anchoring strictly after now skipped it, a hole the
    /// program bus filled with its own black (SNV walk 15.12.2026).
    pub fn anchor_seek(&mut self) {
        let held = self.last_frame.take().map(|f| FillFrame {
            width: f.width,
            height: f.height,
            stride: f.stride,
            video: f.video,
        });
        if self.interval_100ns == 0 {
            self.anchor();
        } else {
            let now = self.now_100ns();
            let pending = self.next_boundary_100ns;
            self.anchor_at(super::latched_boundary_100ns(now, pending, self.grid_fps));
        }
        self.seek_settling = true;
        if let Some(fill) = self.standby_fill.as_mut() {
            // #391 review: a seek before a crossfading item's first picture
            // keeps the old picture its pre-roll held, never black.
            fill.hold = held
                .or(fill.hold.take())
                .or_else(|| crossfade::from_picture(fill.cross.as_ref()));
            // #378: the operator moved on: no crossfade from before.
            fill.cross = None;
            fill.bridge = None;
        }
    }

    /// #414: a pause that came before the song showed anything takes its first
    /// picture from `pull` and holds it (`Standby::FrozenLast`), without its
    /// sound. Not after a seek: that holds the picture before it.
    pub fn hold_first(&mut self, pull: impl FnOnce() -> Option<PacedFrame>) {
        if self.last_frame.is_none() && !self.seek_settling {
            self.last_frame = pull();
        }
    }

    /// #150: a fresh frame went out. The first one after a seek's
    /// re-anchor is the seek taking effect: count it
    /// (`PacingStats::seeks`). The genlock lock window starts over at the
    /// heartbeat that reads it (`lock_state.rs`), so whatever the seek's
    /// refill did before this frame (the held picture's fills, a resync)
    /// is already in the counters it restarts from, never read as a fault.
    pub(super) fn count_settled_seek(&mut self) {
        if self.seek_settling {
            self.seek_settling = false;
            self.seeks += 1;
            // #391 review: the refill's held picture is no longer shown (a
            // pooled frame or a GPU ring slot): let it go.
            if let Some(fill) = self.standby_fill.as_mut() {
                fill.hold = None;
            }
        }
    }

    /// A boundary with nothing of the song to show (#147): with a standby fill
    /// set (by [`preroll`](Pacer::preroll)), it still carries the standby pair
    /// (the held pre-seek picture, else the black), so the output never has a
    /// hole. Without a fill (the unit tests that pin a bare starve set none)
    /// nothing is sent. An item crossfading in that showed nothing yet keeps
    /// the picture before it (#391 review). Returns
    /// [`ServiceOutcome::Starved`] either way.
    pub(super) fn fill_starved<S: PacedSink>(
        &mut self,
        emit_now: i64,
        stamp_boundary: i64,
        sink: &mut S,
    ) -> ServiceOutcome {
        if let Some(fill) = self.standby_fill.clone() {
            // #391 review: an item crossfading in has shown nothing yet: the
            // picture its pre-roll held stays up, never a black flash.
            let held = fill
                .hold
                .clone()
                .or_else(|| crossfade::from_picture(fill.cross.as_ref()));
            let picture = held.as_ref().unwrap_or(&fill.black);
            self.emit_standby_pair(emit_now, stamp_boundary, picture.view(), sink);
        }
        ServiceOutcome::Starved
    }

    /// The standby pair (#147), the ONE path an idle black, a pre-roll black
    /// and a starve fill leave through: one audio block (`standby_block`:
    /// silence, or a held EOS tail) then the picture by shared reference (a
    /// refcount bump, no pixel copy, #203), stamped like any emit: both on the
    /// boundary (#224).
    pub(super) fn emit_standby_pair<S: PacedSink>(
        &mut self,
        emit_now: i64,
        stamp_boundary: i64,
        picture: StandbyBlack<'_>,
        sink: &mut S,
    ) {
        self.on_emit(emit_now, stamp_boundary);
        let block = self.standby_block();
        sink.submit_shared(
            picture.width,
            picture.height,
            picture.stride,
            picture.video.clone(),
            &block,
            stamp_boundary,
            stamp_boundary,
        );
    }
}

#[path = "pacer_crossfade.rs"]
pub(super) mod crossfade;
pub use crossfade::ScopeEnd;

/// The paced pipeline's pre-roll readiness (#147): the song may anchor once
/// the decoder has OPENED and its first frame is buffered (`primed`). A failed
/// open ends the pre-roll at once, so the caller reports the error. The open
/// result is kept across polls, so the open channel is read exactly once.
#[derive(Debug)]
pub struct PrerollGate<T, E> {
    opened: Option<Result<T, E>>,
}

impl<T, E> PrerollGate<T, E> {
    /// A gate whose decoder has not reported its open result yet.
    pub fn pending() -> Self {
        Self { opened: None }
    }

    /// One readiness poll. `open` reads the decoder's open result without
    /// blocking (`None` = still opening); it is called only until it returns
    /// `Some`. `primed` reports the first frame (or end-of-stream) buffered; it
    /// is consulted only after a successful open. Returns `Some` exactly when
    /// the pre-roll may end: `Some(Err)` on a failed open, `Some(Ok)` once
    /// opened AND primed.
    pub fn poll<O, R>(&mut self, open: O, primed: R) -> Option<Result<T, E>>
    where
        O: FnOnce() -> Option<Result<T, E>>,
        R: FnOnce() -> bool,
    {
        if self.opened.is_none() {
            self.opened = open();
        }
        let opened_and_primed = matches!(self.opened, Some(Ok(_))) && primed();
        if opened_and_primed || matches!(self.opened, Some(Err(_))) {
            self.opened.take()
        } else {
            None
        }
    }
}
