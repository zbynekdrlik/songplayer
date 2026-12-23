//! The CPU canvas side of NDI `SP-program` (an impl split of
//! [`ProgramOutput`], a child module of `program_output.rs`, which is at the
//! 1000-line cap): each boundary's picture made a canvas picture (#223: the
//! fit, or a fade's one pass), then (#388) sent as UYVA, its bars
//! transparent.
//!
//! #388 (the owner's ROZHODNUTÉ 15.12.2026): the canvas picture is NV12 and
//! NV12 has no alpha form in NDI, so every picture goes out as UYVA
//! (`program_canvas::uyva`): the fused kernel paints the NV12 composite as
//! before (its pins untouched), the canvas says what it covers
//! (`Canvas::fit_cover` / `fade_cover`, the kernel's own sides), and one
//! banded pass on the same row bands converts it (4:2:0 → 4:2:2, the alpha
//! plane, the colour made straight where only one side of a fade covers).
//! A canvas picture therefore no longer goes out as the source's own
//! allocation. The standby black is a cached opaque UYVA black (the black is
//! opaque: a standby, Blank). The #228 burn is painted on the UYVA picture
//! (`program_burn::burned_uyva`, its square opaque).
//!
//! #407: while the in-memory alpha switch is off (`ProgramItem::ndi_alpha`,
//! a measurement of what the alpha costs on the wire) the same UYVA buffer
//! goes out as UYVY: NDI reads its first plane, the alpha plane after it is
//! never read ([`wire_format`]).

use std::time::Instant;

use sp_ndi::{AudioFrame, NdiBackend, PixelFormat};

#[cfg(test)]
use super::has_picture;
use super::{Pair, ProgramOutput};
use crate::playback::frame_buf::SharedFrame;
use crate::playback::picture::{CpuMisses, CpuUse};
use crate::playback::program_canvas::FadeSide;
use crate::playback::program_canvas::uyva::{Cover, nv12_to_uyva_into, uyva_len};
use crate::playback::program_item::{ItemFrame, ProgramItem};
use crate::playback::program_transition::{Layout, MixJob, Q8_ONE};
use crate::playback::submit_handoff::SubmitJob;
use crate::playback::submitter::FrameSubmitter;

/// Submit one pair on the program's sender: `video`, a UYVA picture of the
/// `canvas`'s size (#388: stride `width · 2`, the alpha plane after the
/// UYVY plane), stamped on `stamp_100ns`, and `audio` on `audio_tc_100ns`,
/// as `format` says ([`wire_format`]: UYVA, or #407's UYVY of its first
/// plane).
pub(super) fn send<B: NdiBackend>(
    submitter: &mut FrameSubmitter<B>,
    canvas: Layout,
    video: SharedFrame,
    audio: &[AudioFrame],
    (stamp_100ns, audio_tc_100ns): (i64, i64),
    format: PixelFormat,
) {
    submitter.submit_frame_at_boundary_owned(
        canvas.width,
        canvas.height,
        canvas.width * 2,
        video,
        audio,
        stamp_100ns,
        audio_tc_100ns,
        format,
    );
}

/// #407: the FourCC NDI `SP-program` goes out as: UYVA (#388), or UYVY
/// while `item`'s alpha switch is off. No item record (the unit tests'
/// outputs) = UYVA.
pub(super) fn wire_format(item: Option<&ProgramItem>) -> PixelFormat {
    match item {
        Some(item) if !item.ndi_alpha() => PixelFormat::Uyvy,
        _ => PixelFormat::Uyva,
    }
}

/// #388 review: the gain a picture was faded over black at on the producer
/// (Q8, `SharedFrame::gain_q8`; 256 for a missing side or a GPU picture),
/// for its cover (`Cover::faded`).
fn gain_of(job: &Option<SubmitJob>) -> u32 {
    job.as_ref()
        .and_then(|job| job.video.cpu())
        .map_or(Q8_ONE, SharedFrame::gain_q8)
}

/// #223 follow-up: a window boundary's side as `Canvas::fade` reads it: its
/// picture's layout and bytes, or `None` when the side is missing (#279 P2:
/// or a GPU picture, counted in `misses`: the black).
fn fade_side<'a>(job: &'a Option<SubmitJob>, misses: &mut CpuMisses) -> FadeSide<'a> {
    let job = job.as_ref()?;
    let video = job.video.cpu_for(CpuUse::Canvas, misses)?;
    Some((Layout::of(job), &video[..], video.place()))
}

impl<B: NdiBackend> ProgramOutput<B> {
    /// #210: the video side of a boundary VBAN already has, then its NDI
    /// pair: a forwarded pair's picture made a canvas picture (#223: as it is
    /// when it already is one, else fitted into the canvas), the standby
    /// black + silence, or a window boundary's mixed picture (#215) + its
    /// crossfaded block, both stamped on the window boundary (#224: the
    /// program's own block); #388: each sent as UYVA. Returns when the video
    /// side started, read off `now` BEFORE the picture is made (#223), so
    /// `health.timing.submit_us` is the fit or the fade's picture, the UYVA
    /// conversion and the NDI submit. #228: a picture that `shown`s an item
    /// frame carries its burn while the switch is on.
    pub(super) fn submit_video(
        &mut self,
        pair: Pair,
        stamp_100ns: i64,
        shown: Option<ItemFrame>,
        now: &impl Fn() -> i64,
    ) -> i64 {
        let start = now();
        let canvas = self.canvas.layout();
        let format = wire_format(self.item.as_deref()); // #407
        match pair {
            Pair::Source(job) => {
                let video = self.source_picture(&job);
                let video = self.burn(video, shown);
                let audio_tc = job.audio_tc_100ns;
                send(
                    &mut self.submitter,
                    canvas,
                    video,
                    &job.audio,
                    (stamp_100ns, audio_tc),
                    format,
                );
            }
            Pair::Standby => {
                let black = self.uyva_black();
                send(
                    &mut self.submitter,
                    canvas,
                    black,
                    &self.silence,
                    (stamp_100ns, stamp_100ns),
                    format,
                );
            }
            Pair::Mix { mix, audio } => {
                let started = Instant::now();
                let (video, cover) = self.paint_mix(&mix);
                let video = self.uyva(&video, &cover);
                let picture_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
                self.mix_run.boundaries += 1;
                self.mix_run.max_picture_us = self.mix_run.max_picture_us.max(picture_us);
                let video = self.burn(video, shown);
                send(
                    &mut self.submitter,
                    canvas,
                    video,
                    &audio,
                    (stamp_100ns, stamp_100ns),
                    format,
                );
            }
        }
        start
    }

    /// #223 + #251: a forwarded pair's canvas picture: fitted (or passed
    /// through), or — blended by the pacer toward the next frame — both
    /// frames in ONE pass (`Canvas::fade`, the next one at its weight);
    /// #388: as UYVA, by what it covers (#388 review: a picture faded on the
    /// producer by its gain, `Cover::faded`). #279 P2: a GPU picture is a counted
    /// miss: the black (a GPU blend partner: that side black).
    fn source_picture(&mut self, job: &SubmitJob) -> SharedFrame {
        let layout = Layout::of(job);
        let Some(video) = job.video.cpu_for(CpuUse::Canvas, &mut self.canvas_misses) else {
            return self.uyva_black();
        };
        let (picture, cover) = match &job.blend {
            Some(blend) => {
                let next = blend.video.cpu_for(CpuUse::Canvas, &mut self.canvas_misses);
                let gains = [video.gain_q8(), next.map_or(Q8_ONE, SharedFrame::gain_q8)];
                // #392: the blended picture is fitted in its own layout.
                let next = next.map(|next| {
                    let (width, height, stride) = (blend.width, blend.height, blend.stride);
                    let len = next.len();
                    (
                        Layout {
                            width,
                            height,
                            stride,
                            len,
                        },
                        &next[..],
                        next.place(),
                    )
                });
                let shown = Some((layout, &video[..], video.place()));
                let weight = blend.weight_q8;
                let picture = self.canvas.fade(shown, next, weight, &self.bands);
                let cover = self.canvas.fade_cover(shown, next, weight);
                (picture, cover.faded(gains))
            }
            None => {
                let picture = self.canvas.fit(layout, video, &self.bands);
                let cover = self.canvas.fit_cover(layout, video);
                (picture, cover.faded([video.gain_q8(), Q8_ONE]))
            }
        };
        self.uyva(&picture, &cover)
    }

    /// #388: the NV12 canvas picture `nv12` as UYVA, its alpha by `cover`,
    /// converted in the sender's row bands into a pooled buffer.
    fn uyva(&self, nv12: &SharedFrame, cover: &Cover) -> SharedFrame {
        let canvas = self.canvas.layout();
        let mut out = sp_decoder::frame_pool::take(uyva_len(canvas.width, canvas.height));
        nv12_to_uyva_into(canvas, nv12, cover, &self.bands, &mut out);
        SharedFrame::new(out)
    }

    /// #388: the canvas's opaque UYVA black — the standby picture (built
    /// once, then an `Arc` clone).
    fn uyva_black(&mut self) -> SharedFrame {
        let canvas = self.canvas.layout();
        self.ndi.black.get(canvas.width, canvas.height)
    }

    /// #279 P2: how many GPU pictures the canvas could not fit (the tests'
    /// view).
    #[cfg(test)]
    pub(crate) fn canvas_misses(&self) -> u64 {
        self.canvas_misses.count()
    }

    /// #215: the NV12 canvas picture of a window boundary
    /// ([`paint_mix`](Self::paint_mix)), before its UYVA conversion, `None`
    /// when neither side is here — the tests' view of it.
    #[cfg(test)]
    pub(crate) fn mix_picture(&mut self, mix: &MixJob) -> Option<(Layout, SharedFrame)> {
        if !has_picture(mix) {
            return None;
        }
        Some((self.canvas.layout(), self.paint_mix(mix).0))
    }

    /// #223: how many canvas fit plans the sender built so far — the tests'
    /// view of `Canvas::built`.
    #[cfg(test)]
    pub(crate) fn fit_plans(&self) -> u64 {
        self.canvas.built()
    }

    /// #215 + #223: the picture of a window boundary, in the canvas, exactly
    /// its bytes, painted in ONE pass (`Canvas::fade`, #223 follow-up): the
    /// incoming picture blended over the outgoing one at the boundary's
    /// weight, each one fitted into the canvas as it is read when it is not a
    /// canvas picture (no fitted scratch, no second pass), a missing side the
    /// canvas's studio black, in the sender's row bands into a pooled
    /// buffer; #388: and what it covers.
    fn paint_mix(&mut self, mix: &MixJob) -> (SharedFrame, Cover) {
        let misses = &mut self.canvas_misses;
        let (from, to) = (fade_side(&mix.from, misses), fade_side(&mix.to, misses));
        let fitted = [from, to]
            .into_iter()
            .flatten()
            .any(|(layout, _, _)| !self.canvas.holds(layout));
        let weight = mix.weight_q8();
        let video = self.canvas.fade(from, to, weight, &self.bands);
        self.mix_run.fitted += u64::from(fitted);
        let gains = [gain_of(&mix.from), gain_of(&mix.to)];
        (video, self.canvas.fade_cover(from, to, weight).faded(gains))
    }
}
