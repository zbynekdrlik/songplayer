//! What the paced decode producer hands the emit thread (#147, #257): each
//! decoded frame with its audio, and past the video's end the HELD last frame
//! with the audio still to play.
//!
//! A song ends when its AUDIO has played (audio is the master clock). Before
//! #257 the producer stopped at the video's end, and the decoder read the
//! audio only up to the last frame plus its 250 ms lead: a file whose audio
//! runs longer lost the rest (on SNV: a dub's 7.8 s tail, one `underrun_end`
//! at every natural end). Now [`DecodeProducer::next_item`] goes on past the
//! video's end with the decoder's held steps (`SplitSyncedDecoder::next_held`),
//! each one the last frame again (an `Arc` bump, never a pixel copy) at the
//! next frame time with the audio up to it plus the lead. They are ordinary
//! queue items, so the emit loop paces them on the grid (one boundary per
//! slot) and serves its commands between them as it does mid-song: a skip
//! or a stop ends the song at once, a seek goes back into the picture. The
//! steps stop when the audio ended, or at `AUDIO_PAST_VIDEO_MAX_MS` (the rest
//! is cut and the song's end counts one `underrun_end`).
//!
//! #277: a video whose picture stops long before the video reader's own
//! duration has no held tail: the song ends there as a FAILURE
//! ([`DecodeProducer::early_end`], `playback::early_end`), never as its
//! natural end.
//!
//! #279 P3a: a frame the GPU-resident reader copied into its pipeline's
//! ring (`DecodedVideoFrame::gpu`) becomes a `Picture::Gpu`; the preview
//! taps get no picture of it before P3b, only its audio (a viewer watching
//! then is a counted miss). Each change of the decoded frames' kind (the
//! song's first frame's, a fall back mid-song) is reported once
//! ([`DecodeProducer::take_kind_change`]) for the GPU-resident table.
//!
//! #318: a video read that blocks (a GPU display reconfiguration held Media
//! Foundation's D3D11 decoder 0.5–0.75 s on SNV) must never starve the
//! audio. The video reader runs on its own thread (`sp_decoder::video_thread`)
//! and [`DecodeProducer::poll_item`] waits for the next picture only while it
//! is not due ([`picture_is_late`]); once it is, it hands out a LATE step:
//! the held picture again with the audio up to the step's time plus the lead
//! (`SplitSyncedDecoder::next_late`, the same item shape as the #257 tail).
//! When pictures come back, those at or before the last late step are
//! dropped: the picture catches up to the audio, the audio never waits.
//!
//! The Windows producer thread (`pipeline_paced::run_decode_producer`) only
//! opens the readers and pushes what this hands it, so every item is built
//! and tested here, on Linux.

use std::collections::VecDeque;
use std::num::NonZeroU64;
use std::time::Duration;

use sp_core::fit::Place;
use sp_core::genlock::GENLOCK_GRID_FPS;
use sp_core::presentation_trim::Part;
use sp_decoder::{
    DecodedAudioFrame, DecodedVideoFrame, DecoderError, SplitSyncedDecoder, Synced, fade_nv12_into,
    fade_weight,
};
use sp_gpu::{GpuFrame, Q8_ONE, SmallRead};
use tracing::info;

use crate::playback::early_end::EarlyEnd;
use crate::playback::frame_buf::SharedFrame;
use crate::playback::pacer::{PacedFrame, Pacer};
use crate::playback::picture::{Picture, PreviewMisses};
use crate::playback::pipeline::{real_seek_ms, real_start_ms};
use crate::playback::preview::preview_stream::DecodeTaps;

/// A frame handed from the decode producer to the emit consumer (#147): the
/// paced frame, the ABSOLUTE decoded position (ms) for the pipeline's Position
/// events, and whether the decoder had handed out the song's last audio sample
/// with it (#257, `SplitSyncedDecoder::audio_ended`).
pub type QueuedFrame = (PacedFrame, u64, bool);

/// How long the producer waits for the next picture in one look while it is
/// not due yet (#318): the queue and a seek or a stop are looked at between
/// two looks.
pub const LATE_POLL: Duration = Duration::from_millis(5);

/// The share of a frame period (%) since the emit thread last took an item
/// after which the next picture is late (#318, [`picture_is_late`]): just
/// under one period, so the late step is queued about when the emit thread
/// pulls its next item.
pub const LATE_AFTER_PERCENT: u64 = 90;

/// The items a late run keeps queued (#318): one late step per pop would
/// supply less than real time whenever the emit thread pops less often than
/// a source frame period (a 24 fps song on the 30 fps grid pops every one or
/// two boundaries) or more than one item a boundary (60 fps), so the run
/// tops the queue up to this depth instead.
pub const LATE_QUEUE_DEPTH: usize = 3;

/// Whether the next picture is late (#318): the emit thread took its last
/// item at least [`LATE_AFTER_PERCENT`] of a frame period (`period_ms`) ago,
/// so it is about to pull one more, AND the queue is empty, or, once a late
/// run began (`in_late_run`, `SplitSyncedDecoder::in_late_run`), holds fewer
/// than [`LATE_QUEUE_DEPTH`] items. Before the emit thread took any item
/// (`None`: the pre-roll) nothing is late.
pub fn picture_is_late(
    queued: usize,
    since_last_pop_us: Option<u64>,
    period_ms: u64,
    in_late_run: bool,
) -> bool {
    let room = queued == 0 || (in_late_run && queued < LATE_QUEUE_DEPTH);
    room && since_last_pop_us
        .is_some_and(|us| us.saturating_mul(100) >= period_ms * 1000 * LATE_AFTER_PERCENT)
}

/// Start a song just opened at `start_position_ms`, as its item's part,
/// before its first picture is read; where it really starts (#217).
///
/// With no points: `real_start_ms`, so a start the decoder refuses plays
/// from 0. #376: an item gets its part first (the decoder fades it and ends
/// at its end point), and with a point set it must land on its start.
///
/// # Errors
///
/// A trimmed item's start the decoder refused: nothing from before the start
/// point may go out, so the item fails like a failed open.
pub fn start_song(
    decoder: &mut SplitSyncedDecoder,
    (start_position_ms, part): (Option<u64>, Part),
    playlist_id: i64,
) -> Result<u64, String> {
    if part != Part::default() {
        info!(
            playlist_id,
            start_position_ms,
            ?part,
            "paced producer: a presentation item"
        );
        decoder.set_part(part);
    }
    if part.trim.is_whole() {
        let seek = |ms| decoder.seek(ms);
        let who = "paced producer";
        return Ok(real_start_ms(start_position_ms, seek, playlist_id, who));
    }
    let Some(ms) = start_position_ms else {
        return Ok(0);
    };
    decoder
        .seek(ms)
        .map(|()| ms)
        .map_err(|e| format!("the start point {ms} ms was refused: {e}"))
}

/// #378: the length a song reports (`Started`, the title clock, the bar): the
/// file's, or for a photo (`Part::still`) the time it stands, its armed end
/// point (a photo's file is a 1 s clip).
pub fn reported_duration_ms(file_ms: u64, part: &Part) -> u64 {
    match part.trim.end_ms.filter(|_| part.still) {
        Some(end_ms) => end_ms.max(file_ms),
        None => file_ms,
    }
}

/// Whether the pre-roll of an opened song may end: its first picture is
/// buffered (`primed`), or, for a presentation item (#376), the operator gave
/// the next command. An item's search for its start can take long, and no
/// command is read during the pre-roll. Ended early, the item still gets its
/// one answer (`Started`), then the emit loop serves the command: a tap, a
/// stop or a pause act at once. A song's pre-roll is as it was.
pub fn preroll_is_over(primed: bool, part: Part, command_waits: bool) -> bool {
    primed || (command_waits && part != Part::default())
}

/// Whether the sound that plays from `from_ms` was cut there (#376): a
/// presentation item from inside its file. Never a song's, whose samples stay
/// as they are.
pub fn starts_cut(part: Part, from_ms: u64) -> bool {
    part != Part::default() && from_ms > 0
}

/// Tell `pacer` that what comes next plays from `from_ms` of its file: a
/// song or an item just opened, and every seek.
pub fn play_from(pacer: &mut Pacer, part: Part, from_ms: u64) {
    pacer.set_cut_edge(starts_cut(part, from_ms));
}

/// How much later (ns) than `wait_ms` the next grid boundary comes (#381).
///
/// An item that starts between two pictures shows the one that stands there.
/// Its sound starts with it, so every picture after it, off the grid, waited
/// up to a slot for its boundary while the sound ran on. The first picture's
/// time lies this much before the start instead: the next one lands on the
/// grid, and the sound waits as long behind silence.
fn to_the_grid_ns(wait_ms: u64) -> i64 {
    const SECOND_NS: u64 = 1_000_000_000;
    let fps = GENLOCK_GRID_FPS as u64;
    let wait_ns = wait_ms * 1_000_000;
    let slots = (wait_ns * fps).div_ceil(SECOND_NS);
    (slots * SECOND_NS / fps - wait_ns) as i64
}

/// What [`DecodeProducer::poll_item`] hands out (#318).
#[derive(Debug)]
pub enum Next {
    /// An item for the queue.
    Item(QueuedFrame),
    /// The song's end ([`DecodeProducer::next_item`]'s `None`).
    End,
    /// The next picture is not here and no late step was asked for (or there
    /// is nothing to hold, or no audio left to carry): look again.
    NotReady,
}

/// The picture the held steps repeat (#257): the last frame handed on,
/// shared by `Arc`. A web page's producer holds its pictures the same way
/// (`page_producer.rs`, #415).
#[derive(Clone, Debug)]
pub struct Held {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub video: Picture,
}

impl Held {
    /// The picture of a frame handed on.
    pub fn of(frame: &PacedFrame) -> Self {
        Self {
            width: frame.width,
            height: frame.height,
            stride: frame.stride,
            video: frame.video.clone(),
        }
    }

    /// The picture at `gain` of its item's fade (#376): itself at full gain;
    /// else one in CPU memory as a darker copy, #279 P5: one on the graphics
    /// card as the same slot carrying the gain, which the compositor and the
    /// preview apply. The held one stays whole, so a picture that stands goes
    /// through a fade in either direction with the sound. #388 / #392 gap 3:
    /// it keeps its item's placement; #388 review: and carries the gain
    /// either way, so its outputs fade the WHOLE target to black with it (its
    /// bars too), never only the picture's own rectangle.
    pub fn at_gain(&self, gain: f32) -> Picture {
        if gain >= 1.0 {
            return self.video.clone();
        }
        let gain_q8 = u32::from(fade_weight(gain));
        match &self.video {
            Picture::Cpu(nv12) => {
                let mut faded = sp_decoder::frame_pool::take(nv12.len());
                let luma = (self.stride * self.height) as usize;
                fade_nv12_into(nv12, luma, gain, &mut faded);
                Picture::Cpu(SharedFrame::faded(faded, nv12.place(), gain_q8))
            }
            Picture::Gpu(frame) => Picture::Gpu(frame.clone().into_faded(gain_q8)),
        }
    }
}

/// The decode producer's own state: the PTS origin, where it is, the seek
/// generation it pushes under, and the picture past the video's end.
pub struct DecodeProducer {
    /// Where the song really plays from since its start or its last seek
    /// (#217), so a frame's PTS is 0-based.
    pts_offset_ms: u64,
    /// The position of the last item handed out (the origin before one):
    /// where a refused seek leaves the decoder (#217). It follows the late
    /// steps too (#318).
    current_ms: u64,
    /// The position of the last REAL picture handed out (the origin before
    /// one), never a late step's (#320): where #277 measures an early end
    /// from.
    real_ms: u64,
    /// The seek generation the producer pushes under.
    epoch: u64,
    /// The last picture handed on: what the held steps show (#257).
    held: Option<Held>,
    /// #277: the video ended long before its own duration (since the start
    /// or the last seek): the song failed.
    early: Option<EarlyEnd>,
    /// #279 P3b: the watched GPU pictures whose small one could not be read
    /// (their audio still offered).
    preview_misses: PreviewMisses,
    small: SmallPictures,
    /// #279 P3a: whether the last decoded frame lay on the GPU.
    gpu_kind: Option<bool>,
    /// #279 P3a: a change of it not taken yet.
    kind_change: Option<KindChange>,
    /// #392: the item's fade in from black, until a seek.
    from_black: Option<FromBlack>,
}

/// #392: an item's fade in from black ([`DecodeProducer::fading_in_from_black`]).
#[derive(Clone, Copy, Debug)]
pub struct FromBlack {
    /// Where the item starts (ms of its file).
    start_ms: u64,
    fade_ms: NonZeroU64,
}

impl FromBlack {
    /// A fade over `fade_ms` from `start_ms`; `None` for one of 0.
    pub fn new(start_ms: u64, fade_ms: u64) -> Option<Self> {
        NonZeroU64::new(fade_ms).map(|fade_ms| Self { start_ms, fade_ms })
    }

    /// The picture's gain at `ms` of the file: 0 at the start, rising to 1
    /// over the fade and past 1 after it (the caller takes the darker of it
    /// and the item's own gain, at most 1).
    pub fn gain(self, ms: u64) -> f32 {
        ms.saturating_sub(self.start_ms) as f32 / self.fade_ms.get() as f32
    }
}

/// #279 P3a: the decoded frames' kind changed ([`DecodeProducer::take_kind_change`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindChange {
    /// The frames lie on the GPU now (`false`: in CPU memory).
    pub gpu: bool,
    /// It is the song's first frame (else a change mid-song: a fall back).
    pub first: bool,
    /// The frame's size.
    pub size: (u32, u32),
}

impl DecodeProducer {
    /// A producer for a song that really starts at `start_ms` (#217: 0 when
    /// the start seek failed).
    pub fn new(start_ms: u64) -> Self {
        Self {
            pts_offset_ms: start_ms,
            current_ms: start_ms,
            real_ms: start_ms,
            epoch: 0,
            held: None,
            early: None,
            preview_misses: PreviewMisses::default(),
            small: SmallPictures::default(),
            gpu_kind: None,
            kind_change: None,
            from_black: None,
        }
    }

    /// #392: the item fades in from black over `fade_ms` (0: it does not)
    /// from where it starts: the pacer's switch had no picture on the wall
    /// to crossfade from (`Pacer::arm_switch`). Each picture is the darker
    /// of this and the item's own fade-in (never darkened twice); the sound
    /// is untouched, as in a crossfade; a seek forgets it.
    pub fn fading_in_from_black(mut self, fade_ms: u64) -> Self {
        self.from_black = FromBlack::new(self.pts_offset_ms, fade_ms);
        self
    }

    /// #279 P3a: the kind of the decoded frames, when it changed since the
    /// last take (the song's first frame always reports).
    pub fn take_kind_change(&mut self) -> Option<KindChange> {
        self.kind_change.take()
    }

    /// Note a decoded frame's kind ([`Self::take_kind_change`]).
    fn note_kind(&mut self, video: &DecodedVideoFrame) {
        let gpu = video.gpu.is_some();
        if self.gpu_kind != Some(gpu) {
            self.kind_change = Some(KindChange {
                gpu,
                first: self.gpu_kind.is_none(),
                size: (video.width, video.height),
            });
            self.gpu_kind = Some(gpu);
        }
    }

    /// The seek generation the producer pushes under.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// #277: the video ended long before its own duration since the start
    /// or the last seek: the song is a failure, not over.
    pub fn early_end(&self) -> Option<EarlyEnd> {
        self.early
    }

    /// #279 P3b: the GPU pictures a watched preview missed.
    pub fn preview_misses(&self) -> u64 {
        self.preview_misses.count()
    }

    /// The next item for the queue, offered to the preview taps on the way
    /// (`preview.md`): the next decoded frame, or past the video's end a held
    /// step (#257). `Ok(None)` at the song's end: the audio ended, the held
    /// steps reached their bound, or no picture was ever decoded to hold.
    /// #277: also when the video ended early ([`Self::early_end`]), with no
    /// held step: measured at the last picture handed out (or the last frame
    /// a seek's fast-forward decoded, else where the song plays from)
    /// against the video reader's own duration.
    pub fn next_item(
        &mut self,
        decoder: &mut SplitSyncedDecoder,
        taps: &DecodeTaps,
    ) -> Result<Option<QueuedFrame>, DecoderError> {
        match self.poll_item(decoder, taps, None, false)? {
            Next::Item(item) => Ok(Some(item)),
            // With no wait the read blocks: never `NotReady`.
            Next::End | Next::NotReady => Ok(None),
        }
    }

    /// [`next_item`](Self::next_item) that waits for the next picture at
    /// most `wait` (#318; `None`: as long as the read takes). When no
    /// picture came within it: with `late` (the picture is due,
    /// [`picture_is_late`]) a late step, the held picture with the audio up
    /// to its time plus the lead; else (or with no picture to hold, or no
    /// audio left) [`Next::NotReady`].
    pub fn poll_item(
        &mut self,
        decoder: &mut SplitSyncedDecoder,
        taps: &DecodeTaps,
        wait: Option<Duration>,
        late: bool,
    ) -> Result<Next, DecoderError> {
        let ended = match decoder.next_synced_within(wait)? {
            Synced::Frame(video, audio) => {
                let ms = video.timestamp_ms;
                let gain = decoder.gain_at(ms);
                let ended = decoder.audio_ended();
                let mut next = self.frame((video, gain, decoder.place()), audio, ended, taps);
                // #381: an item from between two pictures.
                if let (Next::Item(item), Some(next_ms)) = (&mut next, decoder.next_picture_ms()) {
                    item.0.pts_ns -= to_the_grid_ns(next_ms.saturating_sub(ms));
                }
                return Ok(next);
            }
            // #376: an item's picture stands: a step like the held tail's.
            Synced::Stands(ms, audio) => {
                let at = (ms, decoder.gain_at(ms));
                return Ok(self.held_step(at, audio, decoder.audio_ended(), taps));
            }
            Synced::NotReady => false,
            Synced::Ended => true,
        };
        if !ended {
            if !late || self.held.is_none() {
                return Ok(Next::NotReady);
            }
            let Some((ms, audio)) = decoder.next_late()? else {
                return Ok(Next::NotReady);
            };
            let at = (ms, decoder.gain_at(ms));
            return Ok(self.held_step(at, audio, decoder.audio_ended(), taps));
        }
        let next = self.after_the_video(decoder, taps)?;
        if matches!(next, Next::End) {
            self.small.hand_on_all(&mut self.preview_misses, taps);
        }
        Ok(next)
    }

    /// A decoded frame: held whole, and handed on as the first step of the
    /// held picture, at its item's `gain` (#376; a song's is 1: the decoded
    /// buffer itself, no copy); #388 / #392 gap 3: placed by its item's mode
    /// (`place`) on every target.
    fn frame(
        &mut self,
        (video, gain, place): (DecodedVideoFrame, f32, Place),
        audio: Vec<DecodedAudioFrame>,
        audio_ended: bool,
        taps: &DecodeTaps,
    ) -> Next {
        self.note_kind(&video);
        let ms = video.timestamp_ms;
        self.real_ms = ms;
        self.held = Some(Held::of(&to_paced_frame_as(video, Vec::new(), 0, place)));
        self.held_step((ms, gain), audio, audio_ended, taps)
    }

    /// Past the video's end: the held tail (#257), or the song's end.
    fn after_the_video(
        &mut self,
        decoder: &mut SplitSyncedDecoder,
        taps: &DecodeTaps,
    ) -> Result<Next, DecoderError> {
        // A seek to or past the last frame: the last frame its fast-forward
        // decoded is the picture to hold.
        let before_end = decoder.take_frame_before_end();
        // #320: from the last REAL picture, never a late step's time.
        let at_ms = before_end
            .as_ref()
            .map_or(self.real_ms, |last| last.timestamp_ms);
        self.real_ms = at_ms;
        // #376: an item that reached its end point is over, however long its
        // last picture stood (a slide in a recording of varying frame rate).
        let early = EarlyEnd::of(at_ms, decoder.video_duration_ms());
        if let Some(early) = early.filter(|_| !decoder.reached_end_point()) {
            self.early = Some(early);
            return Ok(Next::End);
        }
        if let Some(last) = before_end {
            let place = decoder.place();
            self.held = Some(Held::of(&to_paced_frame_as(last, Vec::new(), 0, place)));
        }
        if self.held.is_none() {
            return Ok(Next::End);
        }
        let Some((ms, audio)) = decoder.next_held()? else {
            return Ok(Next::End);
        };
        let at = (ms, decoder.gain_at(ms));
        Ok(self.held_step(at, audio, decoder.audio_ended(), taps))
    }

    /// A step on the held picture at `ms` (and its fade's gain there, #376)
    /// with `audio` (#257's tail, #318's late steps); [`Next::End`] with no
    /// picture held.
    fn held_step(
        &mut self,
        (ms, gain): (u64, f32),
        audio: Vec<DecodedAudioFrame>,
        audio_ended: bool,
        taps: &DecodeTaps,
    ) -> Next {
        let Some(held) = &self.held else {
            return Next::End;
        };
        // #392: the darker of its own fade-in and the fade from black.
        let gain = self
            .from_black
            .map_or(gain, |black| gain.min(black.gain(ms)));
        let video = held.at_gain(gain);
        match &video {
            Picture::Cpu(nv12) => {
                self.small.hand_on_all(&mut self.preview_misses, taps);
                taps.offer_picture(held.width, held.height, held.stride, nv12, &audio)
            }
            Picture::Gpu(frame) => self
                .small
                .offer(&mut self.preview_misses, taps, frame, &audio),
        }
        self.current_ms = ms;
        let frame = PacedFrame {
            pts_ns: pts_ns(ms, self.pts_offset_ms),
            width: held.width,
            height: held.height,
            stride: held.stride,
            video,
            audio: paced_audio(audio, self.pts_offset_ms),
        };
        Next::Item((frame, ms, audio_ended))
    }

    /// Seek the decoder and adopt where the song really plays on from (#217,
    /// `real_seek_ms`: the asked position, or where the producer was when the
    /// decoder refused the seek) as the new PTS origin, and the new epoch.
    /// A seek that moved the decoder drops the held picture (#257 review):
    /// the frame it lands on, or the last one its fast-forward decoded,
    /// replaces it; a refused seek keeps it (nothing moved). Returns that
    /// position, which the pipeline reports (`Seeked`).
    pub fn seek(
        &mut self,
        decoder: &mut SplitSyncedDecoder,
        position_ms: u64,
        epoch: u64,
        playlist_id: i64,
    ) -> u64 {
        let mut moved = false;
        let real = real_seek_ms(
            position_ms,
            self.current_ms,
            |ms| {
                let done = decoder.seek(ms);
                moved = done.is_ok();
                done
            },
            playlist_id,
            "paced producer",
        );
        if moved {
            self.held = None;
            self.small.line.clear();
            // #320: a refused seek moved nothing, so the last real picture
            // stays where it was (a late run's `current_ms` is no picture).
            self.real_ms = real;
        }
        // #277: the video plays again from here.
        self.early = None;
        // #392: the operator moved on, as a seek forgets the crossfade.
        self.from_black = None;
        self.pts_offset_ms = real;
        self.current_ms = real;
        self.epoch = epoch;
        real
    }
}

/// #279 P3b: how many pictures later a GPU picture's small one is read: the
/// taps are offered a picture right after the decoder wrote it, when the
/// graphics card has not drawn it yet. It keeps no slot of the ring from the
/// decoder: these are the newest of the decode queue's pictures.
const SMALL_LATER: usize = 6;

/// #279 P3b: the small NV12 of the GPU pictures for the preview taps, each
/// [`SMALL_LATER`] pictures late and its sound with it.
#[derive(Default)]
struct SmallPictures {
    line: VecDeque<(GpuFrame, Vec<DecodedAudioFrame>)>,
    bytes: Vec<u8>,
    /// #279 P5: a fading one, darkened by its frame's gain.
    faded: Vec<u8>,
}

impl SmallPictures {
    /// The next picture. Nobody watching: nothing is offered, and the ring
    /// makes no small pictures.
    fn offer(
        &mut self,
        misses: &mut PreviewMisses,
        taps: &DecodeTaps,
        frame: &GpuFrame,
        audio: &[DecodedAudioFrame],
    ) {
        let wanted = taps.wants_picture();
        frame.want_small(wanted);
        if !wanted {
            return self.line.clear();
        }
        self.line.push_back((frame.clone(), audio.to_vec()));
        if self.line.len() > SMALL_LATER {
            self.hand_on(misses, taps);
        }
    }

    /// Every picture still in the line (one from CPU memory follows, or the
    /// song is over).
    fn hand_on_all(&mut self, misses: &mut PreviewMisses, taps: &DecodeTaps) {
        while !self.line.is_empty() {
            self.hand_on(misses, taps);
        }
    }

    /// The oldest one to the taps. One that was asked for and cannot be read
    /// is a miss, counted in `misses` (and WARNed, rate-limited), its sound
    /// still offered; one written before somebody watched is none.
    fn hand_on(&mut self, misses: &mut PreviewMisses, taps: &DecodeTaps) {
        let Some((frame, audio)) = self.line.pop_front() else {
            return;
        };
        match frame.read_small(&mut self.bytes) {
            SmallRead::Read((w, h)) => {
                let gain_q8 = frame.gain_q8();
                // As it is: only the copy is saved, a gain is never above one.
                let shown = if gain_q8 == Q8_ONE {
                    &self.bytes
                } else {
                    let gain = gain_q8 as f32 / Q8_ONE as f32;
                    fade_nv12_into(&self.bytes, (w * h) as usize, gain, &mut self.faded);
                    &self.faded
                };
                return taps.offer_picture(w, h, w, shown, &audio);
            }
            SmallRead::Missed => {
                misses.note_now(&frame);
            }
            SmallRead::NotAsked => {}
        }
        taps.offer_audio(&audio);
    }
}

/// A 0-based PTS in ns: `ms` from the origin `pts_offset_ms` (a position
/// before the origin reads 0).
fn pts_ns(ms: u64, pts_offset_ms: u64) -> i64 {
    (ms.saturating_sub(pts_offset_ms) as i64).saturating_mul(1_000_000)
}

/// The decoded audio chunks as the pacer takes them: each keeps its MEDIA
/// time on the same 0-based origin (in `timecode_100ns`), which the pacer
/// uses to align the audio to the picture (#148 design v2). The boundary
/// block it submits is stamped on its boundary (#224).
fn paced_audio(audio: Vec<DecodedAudioFrame>, pts_offset_ms: u64) -> Vec<sp_ndi::AudioFrame> {
    audio
        .into_iter()
        .map(|af| sp_ndi::AudioFrame {
            timecode_100ns: Some((af.timestamp_ms as i64 - pts_offset_ms as i64) * 10_000),
            data: af.data,
            channels: af.channels,
            sample_rate: af.sample_rate,
        })
        .collect()
}

/// Convert an MF-decoded video frame + its audio chunks into a [`PacedFrame`].
/// `pts_offset_ms` is subtracted so the PTS is measured from playback start
/// (0-based), the origin the pacer maps onto the wall grid.
pub fn to_paced_frame(
    video: DecodedVideoFrame,
    audio: Vec<DecodedAudioFrame>,
    pts_offset_ms: u64,
) -> PacedFrame {
    to_paced_frame_as(video, audio, pts_offset_ms, Place::Target)
}

/// [`to_paced_frame`], #388 / #392 gap 3: a presentation item's picture
/// placed by its mode (`place`) on every target: `SharedFrame::placed` in
/// CPU memory, `GpuFrame::into_placed` in a ring slot;
/// a song's is `Place::Target`, each target's own rule.
fn to_paced_frame_as(
    video: DecodedVideoFrame,
    audio: Vec<DecodedAudioFrame>,
    pts_offset_ms: u64,
    place: Place,
) -> PacedFrame {
    PacedFrame {
        pts_ns: pts_ns(video.timestamp_ms, pts_offset_ms),
        width: video.width,
        height: video.height,
        stride: video.stride,
        // Wrap the decoded NV12 buffer ONCE on the producer thread (#203 2b);
        // every downstream hop (pacer repeat, handoff, submit holdover, a held
        // step) is an `Arc` bump of this allocation, recycled to the frame pool
        // on last drop. #279 P3a: a frame in a ring slot travels as itself.
        video: match video.gpu {
            Some(frame) => Picture::Gpu(frame.into_placed(place)),
            None => Picture::Cpu(SharedFrame::placed(video.data, place)),
        },
        audio: paced_audio(audio, pts_offset_ms),
    }
}

#[cfg(test)]
#[path = "paced_producer_tests.rs"]
mod tests;
