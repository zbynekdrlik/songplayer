//! Trait-based A/V sync that drives a [`VideoStream`] and an [`AudioStream`]
//! with audio-as-master-clock. Cross-platform.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use tracing::debug;

use crate::error::DecoderError;
use crate::stream::{AudioStream, FramePoll, VideoStream};
use crate::types::{DecodedAudioFrame, DecodedVideoFrame};

#[path = "split_sync_part.rs"]
mod part;
pub use part::EDGE_FADE_MS;

/// What [`SplitSyncedDecoder::next_synced_within`] found (#318).
#[derive(Debug)]
pub enum Synced {
    /// The next frame and its audio (as [`SplitSyncedDecoder::next_synced`]).
    Frame(DecodedVideoFrame, Vec<DecodedAudioFrame>),
    /// The video ended (since the last seek).
    Ended,
    /// The next picture was not ready within the wait: the audio may go on
    /// on the held picture ([`SplitSyncedDecoder::next_late`]).
    NotReady,
    /// A presentation item's picture stands (#376, `split_sync_part.rs`): the
    /// last one again at this time (ms), with the audio up to it plus the
    /// lead. Never for a song.
    Stands(u64, Vec<DecodedAudioFrame>),
}

/// The steps held while the next picture is late (#318,
/// [`SplitSyncedDecoder::next_late`]): where they count from, how many went
/// out, and the audio line the picture must pass to be shown again.
#[derive(Debug, Default)]
struct LateRun {
    /// The last frame delivered when the run began.
    base_ms: Option<u64>,
    /// Steps handed out in this run.
    steps: u64,
    /// The last step's time: a frame at or before it is dropped.
    line_ms: Option<u64>,
}

/// Default tolerance for pairing audio chunks to a video frame (ms).
pub const DEFAULT_TOLERANCE_MS: u64 = 40;

/// Maximum number of video frames [`SplitSyncedDecoder::next_synced`] will
/// decode-and-discard chasing a post-seek target before it gives up and delivers
/// whatever frame it has. A YouTube AV1 keyframe interval is ~150–300 frames; 600
/// (~20 s at 30 fps) covers the worst real case with headroom while BOUNDING the
/// discard so a target past end-of-stream can never spin the decode loop (#192
/// round 5).
pub const MAX_SEEK_DISCARD_FRAMES: u32 = 600;

/// Maximum duration disagreement between video and audio sidecars before
/// [`SplitSyncedDecoder::new`] warns.
pub const DURATION_MISMATCH_WARN_MS: u64 = 100;

/// Pure predicate extracted so unit tests can exercise the `>`
/// comparison at the 100ms boundary without capturing tracing output.
pub(crate) fn is_duration_mismatch(v_dur: u64, a_dur: u64) -> bool {
    v_dur.abs_diff(a_dur) > DURATION_MISMATCH_WARN_MS
}

/// The longest the picture holds the video's last frame while the song's
/// audio plays on past it (#257). Audio is the master clock: a song ends
/// when its AUDIO has played, so a file whose audio outlasts its picture plays
/// the rest on the held last frame ([`SplitSyncedDecoder::next_held`]).
///
/// Real tails are short. SNV's cached songs pair within ±30 ms; the one
/// longer file in four days of its ledger was a dub with 7.8 s of the Live
/// session's drain silence, which the dub worker no longer writes (#257); a
/// dub's own last sentence trails the original by its placement latency
/// (clamped to at most 6 s). 15 s holds all of that with room to spare, while
/// a broken pair (a truncated video) never freezes the wall on one picture
/// for minutes: the audio past the bound is never read, and the pacer counts
/// that song's end as ONE `underrun_end`, so the ledger names the file.
pub const AUDIO_PAST_VIDEO_MAX_MS: u64 = 15_000;

/// The most sound one take hands out, from its first chunk's time (ms).
///
/// A structural bound, far above any use: a picture's take spans the gap to
/// the picture before it plus the lead, and the pacer keeps 2 s of sound at
/// most, so a gap over ~1.75 s lost sound to that cap already. Sound for a
/// gap of up to this bound less the lead comes out exactly as before. A
/// deadline gone wrong then gives a short, wrong result, never a whole file
/// read into memory at once (#376).
pub const AUDIO_READ_MAX_MS: u64 = 10_000;

/// The cadence of the held steps when the video reports no usable frame rate
/// (#257).
const HELD_FALLBACK_FPS: u64 = 30;

/// The video frame rates the held steps trust (#257 review), inclusive:
/// 1000/1 would push 15 000 steps into the 15 s bound, and under 0.6 fps one
/// step would carry more than the grid's 2 s cap of audio.
const HELD_MIN_FPS: u64 = 10;
const HELD_MAX_FPS: u64 = 120;

/// The offset (ms) of held step `k` past its base on the video's own frame
/// cadence `num/den`: `⌊k·1000·den/num⌋`, from the base every time, so a
/// long tail never drifts. A rate outside [`HELD_MIN_FPS`]..=[`HELD_MAX_FPS`]
/// (a zero term included) holds at [`HELD_FALLBACK_FPS`].
fn held_offset_ms(k: u64, frame_rate: (u32, u32)) -> u64 {
    let (num, den) = held_rate(frame_rate);
    k * 1000 * den / num
}

/// The rate the held steps count in ([`held_offset_ms`]).
fn held_rate((num, den): (u32, u32)) -> (u64, u64) {
    let (num, den) = (u64::from(num), u64::from(den));
    if den == 0 || num < HELD_MIN_FPS * den || num > HELD_MAX_FPS * den {
        (HELD_FALLBACK_FPS, 1)
    } else {
        (num, den)
    }
}

/// The position (ms) a seek to `position_ms` asks the VIDEO reader for
/// (#257 review): at most one frame before the video's `duration_ms`, so a
/// seek past the picture's end (a Pause in the held tail, then ▶) lands on a
/// frame the video has. Media Foundation may refuse a position past its end
/// or land at end-of-stream with no frame to hold. The fast-forward and the
/// audio keep `position_ms`. A video of unknown duration (0) is asked the
/// position itself.
fn video_seek_ms(position_ms: u64, duration_ms: u64, frame_rate: (u32, u32)) -> u64 {
    if duration_ms > 0 {
        position_ms.min(duration_ms.saturating_sub(held_offset_ms(1, frame_rate)))
    } else {
        position_ms
    }
}

/// The picture held past the video's end (#257): whether the video ended,
/// where the held steps start and how many went out. A seek starts it anew.
#[derive(Debug, Default)]
struct HeldTail {
    /// The video reader returned end-of-stream since the last seek; it is
    /// not read again until the next seek.
    video_ended: bool,
    /// The last REAL frame delivered since the last seek: the 15 s bound
    /// counts from it (#320), never from a late step.
    last_frame_ms: Option<u64>,
    /// The last late step since that frame (#318, #320): the steps go on
    /// after it (never back before it), so a late run that meets the
    /// video's end holds on from where the run left off.
    late_ms: Option<u64>,
    /// Where the song plays from since the last seek (0 at the open): the
    /// first step when no frame was delivered since (a seek past the last
    /// frame).
    origin_ms: u64,
    /// Steps handed out since the video ended.
    steps: u64,
}

impl HeldTail {
    /// The tail of a song that plays from `origin_ms` (a seek's position).
    fn from_origin(origin_ms: u64) -> Self {
        Self {
            origin_ms,
            ..Self::default()
        }
    }

    /// The next step's time (ms), counted, or `None` once it would lie more
    /// than [`AUDIO_PAST_VIDEO_MAX_MS`] past the last REAL frame (#320). The
    /// steps follow the last late step, else the last frame delivered, the
    /// first step one frame after it; with no frame delivered since the seek,
    /// the seek's own position, the first step on it (the bound then counts
    /// from there).
    ///
    /// #376: an item's steps end before `item_end_ms` instead, however far
    /// that is.
    fn next_ms(&mut self, frame_rate: (u32, u32), item_end_ms: Option<u64>) -> Option<u64> {
        let (base, first) = match self.late_ms.or(self.last_frame_ms) {
            Some(ms) => (ms, 1),
            None => (self.origin_ms, 0),
        };
        // `.max(k)`: a step is never under 1 ms a step (a real one is >= 8 ms),
        // so a wrong offset can never stop the steps advancing (a mutant of
        // `held_offset_ms` once looped for ever and took a CI runner down).
        let k = first + self.steps;
        let at = base + held_offset_ms(k, frame_rate).max(k);
        let real = self.last_frame_ms.unwrap_or(base);
        let past = match item_end_ms {
            // Both parts of `at` are rounded down to a ms: a step 1 ms before
            // the end is the one at it.
            Some(end) => at + 1 >= end,
            None => at > real + AUDIO_PAST_VIDEO_MAX_MS,
        };
        if past {
            return None;
        }
        self.steps += 1;
        Some(at)
    }
}

/// Cross-platform split-file A/V sync driver.
///
/// Takes a video and audio reader behind trait objects and pairs each video
/// frame with all the audio chunks whose timestamps fall before (or within
/// the audio lead of) that frame — [`DEFAULT_TOLERANCE_MS`] unless built with
/// [`with_audio_lead`](Self::with_audio_lead). Audio is the master clock: the
/// reported duration is the audio stream's duration and every frame is
/// paired against it.
pub struct SplitSyncedDecoder {
    video: Box<dyn VideoStream>,
    audio: Box<dyn AudioStream>,
    pending_audio: VecDeque<DecodedAudioFrame>,
    /// How far past each video frame's timestamp the audio is read and handed
    /// out with it: the `next_synced` deadline is `video_ts + audio_lead_ms`.
    /// The paced path, the only one since #221 lane 3, reads a 250 ms cushion
    /// ahead (#148 v4). The G5 read gate bounds the read-ahead to this lead
    /// plus one chunk.
    audio_lead_ms: u64,
    duration_ms: u64,
    /// After a seek, the sample-accurate audio target the video must fast-forward
    /// to. `SplitSyncedDecoder::seek` seeks the MF video reader keyframe-aligned,
    /// so it lands on the PREVIOUS keyframe (`< target`); `next_synced` then
    /// decodes-and-discards video frames below `target` before pairing, so the
    /// first delivered frame is at `>= target` and the cushion refills and A/V
    /// realign exactly like a fresh Play (#192 round 5). Cleared on the first
    /// delivered frame.
    pending_video_target_ms: Option<u64>,
    /// The audio reader returned end-of-stream (#257): every audio sample of
    /// the song has been read. Cleared by a seek.
    audio_eos: bool,
    /// The picture held past the video's end (#257, [`next_held`](Self::next_held)).
    held: HeldTail,
    /// The last frame a seek's fast-forward decoded before the video ended
    /// (#257): the picture a seek to or past the last frame holds.
    frame_before_end: Option<DecodedVideoFrame>,
    /// Pre-target frames a seek's fast-forward discarded so far (#318: the
    /// fast-forward survives a picture that is not ready yet).
    seek_discarded: u32,
    /// The last of them: [`frame_before_end`](Self::take_frame_before_end)
    /// when the video ends before the target.
    seek_skipped: Option<DecodedVideoFrame>,
    /// The steps held while the next picture is late (#318).
    late: LateRun,
    /// Late steps handed out and late frames dropped since the open (#318).
    late_counts: (u64, u64),
    /// When the video's picture stopped coming (#318 review round 2: the
    /// first `NotReady` since a picture, an end or a seek).
    stall_since: Option<Instant>,
    /// How long it may stay away before the song fails
    /// ([`AUDIO_PAST_VIDEO_MAX_MS`]; tests shorten it).
    stall_limit: Duration,
    /// #376: a presentation item's points and fade (`split_sync_part.rs`).
    part: Option<part::Playing>,
}

impl std::fmt::Debug for SplitSyncedDecoder {
    // Debug output is diagnostic-only — never compared for correctness.
    #[cfg_attr(test, mutants::skip)]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SplitSyncedDecoder")
            .field("audio_lead_ms", &self.audio_lead_ms)
            .field("duration_ms", &self.duration_ms)
            .field("pending_audio_count", &self.pending_audio.len())
            .finish_non_exhaustive()
    }
}

impl SplitSyncedDecoder {
    /// Build from owned readers. Performs the validation / mismatch check.
    pub fn new(
        video: Box<dyn VideoStream>,
        audio: Box<dyn AudioStream>,
    ) -> Result<Self, DecoderError> {
        Self::with_audio_lead(video, audio, DEFAULT_TOLERANCE_MS)
    }

    /// Like [`new`], but reads (and hands out) audio up to `audio_lead_ms` past
    /// each video frame's timestamp. Its caller is the PACED path (250 ms,
    /// #148 v4; #221 lane 3 deleted the SDK-clocked path and its 1540 ms).
    ///
    /// The paced pacer aligns the audio to the picture by MEDIA time, so there
    /// the lead only changes how much audio is buffered — never which sample
    /// plays with which frame.
    pub fn with_audio_lead(
        video: Box<dyn VideoStream>,
        audio: Box<dyn AudioStream>,
        audio_lead_ms: u64,
    ) -> Result<Self, DecoderError> {
        if audio.sample_rate() != 48_000 {
            return Err(DecoderError::Mismatch(format!(
                "audio sample rate must be 48000, got {}",
                audio.sample_rate()
            )));
        }
        let ch = audio.channels();
        if !(1..=2).contains(&ch) {
            return Err(DecoderError::Mismatch(format!(
                "audio channels must be 1 or 2, got {ch}"
            )));
        }
        if video.width() == 0 || video.height() == 0 {
            return Err(DecoderError::Mismatch(format!(
                "video dimensions invalid: {}x{}",
                video.width(),
                video.height()
            )));
        }

        let v_dur = video.duration_ms();
        let a_dur = audio.duration_ms();
        if is_duration_mismatch(v_dur, a_dur) {
            tracing::warn!(
                v_dur,
                a_dur,
                "video/audio duration mismatch beyond {DURATION_MISMATCH_WARN_MS}ms tolerance"
            );
        }

        Ok(Self {
            video,
            audio,
            pending_audio: VecDeque::new(),
            audio_lead_ms,
            duration_ms: a_dur,
            pending_video_target_ms: None,
            audio_eos: false,
            held: HeldTail::default(),
            frame_before_end: None,
            seek_discarded: 0,
            seek_skipped: None,
            late: LateRun::default(),
            late_counts: (0, 0),
            stall_since: None,
            stall_limit: Duration::from_millis(AUDIO_PAST_VIDEO_MAX_MS),
            part: None,
        })
    }

    /// Shorten how long the picture may stay away (#318; tests only).
    #[doc(hidden)]
    pub fn set_stall_limit(&mut self, limit: Duration) {
        self.stall_limit = limit;
    }

    /// One source frame period (ms) as the held steps count it (#318: what
    /// "the next picture is due" means to the producer): `⌊1000·den/num⌋`,
    /// 30 fps for a rate outside 10–120 fps.
    pub fn frame_period_ms(&self) -> u64 {
        held_offset_ms(1, self.video.frame_rate())
    }

    /// Late steps handed out and late frames dropped since the open (#318,
    /// [`next_late`](Self::next_late)).
    pub fn late_counts(&self) -> (u64, u64) {
        self.late_counts
    }

    /// A late run is open (#318): a late step went out and no picture past
    /// its line came since (a seek ends it too).
    pub fn in_late_run(&self) -> bool {
        self.late.line_ms.is_some()
    }

    /// The audio read-ahead deadline past each video frame (ms).
    pub fn audio_lead_ms(&self) -> u64 {
        self.audio_lead_ms
    }

    /// Every audio sample of the song has been handed out with a frame
    /// (#257): the audio reader returned end-of-stream and no chunk waits.
    /// The paced producer passes it on with the frame, so the pacer knows that
    /// a block cut short from then on is the song's own end, not an underrun.
    /// A seek clears it. When the video ends first, the audio past the last
    /// frame's deadline goes out with the held steps
    /// ([`next_held`](Self::next_held)); it stays `false` when the bound
    /// [`AUDIO_PAST_VIDEO_MAX_MS`] leaves audio unread.
    pub fn audio_ended(&self) -> bool {
        self.audio_eos && self.pending_audio.is_empty()
    }

    /// Master-clock duration (audio).
    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    /// The VIDEO reader's own duration (ms), as its container says (#277):
    /// what an early end of the picture is measured against.
    /// [`duration_ms`](Self::duration_ms) is the audio's, the master clock.
    /// #376: at most a trimmed item's armed end point.
    pub fn video_duration_ms(&self) -> u64 {
        let whole = self.video.duration_ms();
        self.end_point_ms().map_or(whole, |end| end.min(whole))
    }

    /// Video width in pixels.
    pub fn width(&self) -> u32 {
        self.video.width()
    }

    /// Video height in pixels.
    pub fn height(&self) -> u32 {
        self.video.height()
    }

    /// Video frame rate forwarded from the reader.
    pub fn frame_rate(&self) -> (u32, u32) {
        self.video.frame_rate()
    }

    /// Forward a seek to both readers. Video first (keyframe-aligned, the one
    /// a broken file refuses): a refused seek then moves nothing, so the
    /// pipeline's report that the song plays on from where it was holds for
    /// both streams (#217 review round 1); audio second (sample-accurate).
    ///
    /// The video reader lands on the previous keyframe (`< position_ms`), so
    /// record `position_ms` as a fast-forward target: [`next_synced`](Self::next_synced)
    /// decodes-and-discards the pre-target video frames before pairing, so the
    /// first delivered frame is at `>= position_ms` and the cushion refills like a
    /// fresh Play (#192 round 5). The video reader is asked at most one frame
    /// before its end (#257 review, `video_seek_ms`): a seek past the
    /// picture's end then fast-forwards to the video's last frame and holds
    /// it from `position_ms` on.
    pub fn seek(&mut self, position_ms: u64) -> Result<(), DecoderError> {
        let video_ms = video_seek_ms(
            position_ms,
            self.video.duration_ms(),
            self.video.frame_rate(),
        );
        self.video.seek(video_ms)?;
        self.audio.seek(position_ms)?;
        self.part_seeked(position_ms);
        self.pending_audio.clear();
        self.pending_video_target_ms = Some(position_ms);
        self.audio_eos = false;
        // #257: the video plays again from here, and its held tail with it.
        self.held = HeldTail::from_origin(position_ms);
        self.frame_before_end = None;
        // #318: a new fast-forward, and no late run past the seek.
        self.seek_discarded = 0;
        self.seek_skipped = None;
        self.late = LateRun::default();
        self.stall_since = None;
        Ok(())
    }

    /// Return the next video frame together with all audio chunks whose
    /// timestamps are at or before `video_ts + audio_lead_ms`.
    ///
    /// Returns `Ok(None)` when the video stream has ended; from then on the
    /// video reader is not read again until a seek, and the audio past the
    /// last frame goes out with [`next_held`](Self::next_held) (#257).
    pub fn next_synced(
        &mut self,
    ) -> Result<Option<(DecodedVideoFrame, Vec<DecodedAudioFrame>)>, DecoderError> {
        let mut before = Vec::new();
        loop {
            match self.next_synced_within(None)? {
                Synced::Frame(video, audio) => {
                    before.extend(audio);
                    return Ok(Some((video, before)));
                }
                Synced::Stands(_, audio) => before.extend(audio),
                // `NotReady` needs a wait; with none the read blocks.
                Synced::Ended | Synced::NotReady => return Ok(None),
            }
        }
    }

    /// [`next_synced`](Self::next_synced) that waits for the next picture
    /// at most `wait` (#318; `None`: as long as the read takes).
    /// [`Synced::NotReady`] when no picture came within it: nothing was
    /// read or consumed, ask again (or hand out a late step,
    /// [`next_late`](Self::next_late)). A picture at or before the last late
    /// step is dropped (decoded, never shown): the picture catches up to the
    /// audio, the audio never waits for it.
    ///
    /// # Errors
    ///
    /// A picture that stays away more than [`AUDIO_PAST_VIDEO_MAX_MS`] from
    /// the first `NotReady` fails the song (#318 review round 2): whatever
    /// the late steps do, also with nothing held or no audio left to carry.
    pub fn next_synced_within(&mut self, wait: Option<Duration>) -> Result<Synced, DecoderError> {
        if self.held.video_ended {
            return Ok(Synced::Ended);
        }
        if let Some((at_ms, audio)) = self.next_standing()? {
            return Ok(Synced::Stands(at_ms, audio));
        }
        let polled = match self.take_ahead() {
            Some(video) => FramePoll::Ready(Some(video)),
            None => self.next_target_video_frame(wait)?,
        };
        if !matches!(polled, FramePoll::NotReady) {
            self.stall_since = None;
        }
        let video = match polled {
            FramePoll::Ready(Some(video)) => video,
            FramePoll::Ready(None) => {
                self.held.video_ended = true;
                return Ok(Synced::Ended);
            }
            FramePoll::NotReady => return self.not_ready(),
        };
        if self.stands_before(&video) {
            self.set_ahead(video);
            return self.next_synced_within(wait);
        }
        self.held.last_frame_ms = Some(video.timestamp_ms);
        self.held.late_ms = None;
        let audio_frames = self.take_audio_until(video.timestamp_ms + self.audio_lead_ms)?;

        debug!(
            video_ts = video.timestamp_ms,
            audio_chunks = audio_frames.len(),
            "SplitSyncedDecoder paired frame"
        );

        Ok(Synced::Frame(video, audio_frames))
    }

    /// The picture is not here (#318): start the stall clock at its first
    /// `NotReady`, fail the song once it ran past the limit.
    fn not_ready(&mut self) -> Result<Synced, DecoderError> {
        let since = *self.stall_since.get_or_insert_with(Instant::now);
        let away = since.elapsed();
        if stall_over(away, self.stall_limit) {
            return Err(DecoderError::Decode(format!(
                "the video gave no picture for {} ms (#318)",
                away.as_millis()
            )));
        }
        Ok(Synced::NotReady)
    }

    /// One step while the next picture is late (#318): the time (ms) the
    /// held picture shows at and the audio up to it plus the lead, exactly as
    /// a held step past the video's end takes its own
    /// ([`next_held`](Self::next_held)). The steps follow the source cadence
    /// from the last frame delivered when the picture became late; a frame at
    /// or before the last step is dropped once the video gives pictures again
    /// ([`next_synced_within`](Self::next_synced_within)). `None` before any
    /// frame since the open or the last seek (no picture to hold), once the
    /// video ended, and once every audio sample went out (nothing to carry).
    ///
    /// # Errors
    ///
    /// A step more than [`AUDIO_PAST_VIDEO_MAX_MS`] past the run's base: a
    /// video that gives no picture for that long fails the song.
    pub fn next_late(&mut self) -> Result<Option<(u64, Vec<DecodedAudioFrame>)>, DecoderError> {
        if self.held.video_ended || self.audio_ended() {
            return Ok(None);
        }
        let Some(last) = self.held.last_frame_ms else {
            return Ok(None);
        };
        let base = *self.late.base_ms.get_or_insert(last);
        let k = self.late.steps.saturating_add(1);
        let at_ms = base + held_offset_ms(k, self.video.frame_rate()).max(k);
        if at_ms > base + AUDIO_PAST_VIDEO_MAX_MS {
            return Err(DecoderError::Decode(format!(
                "the video gave no picture for {} ms past {base} ms (#318)",
                at_ms - base
            )));
        }
        self.late.steps = k;
        self.late.line_ms = Some(at_ms);
        self.late_counts.0 += 1;
        // A video that ends during the run holds on from the last step; the
        // tail's bound still counts from the last real frame (#320).
        self.held.late_ms = Some(at_ms);
        let audio = self.take_audio_until(at_ms + self.audio_lead_ms)?;
        Ok(Some((at_ms, audio)))
    }

    /// One step past the video's end (#257): the time (ms) the held picture,
    /// the video's last frame, shows at, and the audio up to that time plus
    /// the lead, exactly as a frame takes its own. The steps follow the
    /// video's frame cadence from its last frame, or from a seek's position
    /// when the seek landed past the last frame. `None` while the video
    /// plays, once every audio sample went out ([`audio_ended`](Self::audio_ended)),
    /// and past [`AUDIO_PAST_VIDEO_MAX_MS`] (the rest is never read).
    ///
    /// #376: an item's go on to where it ends
    /// ([`item_end_ms`](Self::item_end_ms)), with no audio once that is all
    /// out: the last of it was read the lead ahead, and the picture fades with
    /// what still plays.
    pub fn next_held(&mut self) -> Result<Option<(u64, Vec<DecodedAudioFrame>)>, DecoderError> {
        let item_end_ms = self.item_end_ms();
        if !self.held.video_ended || (self.audio_ended() && item_end_ms.is_none()) {
            return Ok(None);
        }
        let Some(at_ms) = self.held.next_ms(self.video.frame_rate(), item_end_ms) else {
            return Ok(None);
        };
        let audio = self.take_audio_until(at_ms + self.audio_lead_ms)?;
        Ok(Some((at_ms, audio)))
    }

    /// The last frame a seek's fast-forward decoded before the video ended
    /// (#257). A seek to or past the last frame delivers no frame; this is
    /// the picture its audio plays on. Handed out once.
    pub fn take_frame_before_end(&mut self) -> Option<DecodedVideoFrame> {
        self.frame_before_end.take()
    }

    /// Every audio chunk at or before `deadline`: the chunks already waiting
    /// first, then a read until a chunk lands past it (kept for the next
    /// call) or the reader ends (#257: [`audio_ended`](Self::audio_ended)).
    /// Never a chunk more than [`AUDIO_READ_MAX_MS`] past the first one taken:
    /// it waits for the next take.
    fn take_audio_until(&mut self, deadline: u64) -> Result<Vec<DecodedAudioFrame>, DecoderError> {
        let mut audio_frames: Vec<DecodedAudioFrame> = Vec::new();
        let mut first: Option<u64> = None;
        let mut takes = |at: u64| {
            let from = *first.get_or_insert(at);
            at <= deadline && at <= from + AUDIO_READ_MAX_MS
        };

        while let Some(front) = self.pending_audio.front() {
            if takes(front.timestamp_ms) {
                audio_frames.push(self.pending_audio.pop_front().unwrap());
            } else {
                break;
            }
        }

        // Read only when nothing is waiting: a chunk still pending past the
        // deadline means the audio is already ahead. Reading anyway grew
        // `pending_audio` by one chunk per frame (48 ms chunks vs 33/40 ms
        // frames), and `StemMixReader` applies the fader gains at READ time,
        // so that read-ahead was fader latency (#184 G5). The read-ahead stays
        // bounded at `audio_lead_ms` plus one chunk.
        if self.pending_audio.is_empty() {
            loop {
                let Some(af) = self.next_chunk()? else {
                    // #257: the audio ended; `audio_ended` says so.
                    self.audio_eos = true;
                    break;
                };
                if takes(af.timestamp_ms) {
                    audio_frames.push(af);
                } else {
                    self.pending_audio.push_back(af);
                    break;
                }
            }
        }
        Ok(audio_frames)
    }

    /// Pull the next video frame to DELIVER, honouring a pending post-seek target.
    ///
    /// After a seek the MF reader lands on the previous keyframe, so decode-and-
    /// discard every frame whose `timestamp_ms < target` (bounded by
    /// [`MAX_SEEK_DISCARD_FRAMES`] so a target past end-of-stream can never spin),
    /// then deliver the first frame at `>= target`. A seek that lands exactly on
    /// the target discards nothing (the boundary is inclusive). End-of-stream
    /// during the fast-forward returns `Ok(None)` and keeps the last frame it
    /// decoded for [`take_frame_before_end`](Self::take_frame_before_end)
    /// (#257). With no pending target the plain next frame is returned. The
    /// target is cleared once consumed.
    ///
    /// #318: each read waits at most `wait` (`None`: as long as it takes); a
    /// picture not ready returns [`FramePoll::NotReady`] and the fast-forward
    /// goes on where it was at the next call. After a late run a frame at or
    /// before its last step is dropped, the first one past it ends the run.
    ///
    /// #376, for a presentation item only:
    ///
    /// - a picture at or past the armed end point is the end-of-stream;
    /// - the first picture after a seek is the one that STANDS at the target
    ///   (the last one before it), at the target's time, and the next one
    ///   follows ([`start_between`](Self::start_between));
    /// - with a point set the fast-forward has no frame bound;
    /// - the fast-forward returns [`FramePoll::NotReady`] once `wait` is over,
    ///   so a stop or another seek is served in the middle of a long one.
    fn next_target_video_frame(
        &mut self,
        wait: Option<Duration>,
    ) -> Result<FramePoll, DecoderError> {
        let slice_end = self.search_slice_end(wait);
        loop {
            let polled = match wait {
                None => FramePoll::Ready(self.video.next_frame()?),
                Some(wait) => self.video.poll_frame(wait)?,
            };
            let FramePoll::Ready(frame) = polled else {
                return Ok(FramePoll::NotReady);
            };
            let Some(v) = frame.filter(|v| !self.is_past_end_point(v.timestamp_ms)) else {
                // End-of-stream before reaching the target: no frame left, and
                // the last one decoded is what the audio past it plays on (#257).
                if self.pending_video_target_ms.take().is_some() {
                    self.frame_before_end = self.seek_skipped.take();
                }
                // A late run ends with the video (review round 2): the tail
                // holds on from its last step (`held.late_ms`), bounded from
                // the last real frame (#320).
                self.late = LateRun::default();
                return Ok(FramePoll::Ready(None));
            };
            if let Some(target) = self.pending_video_target_ms {
                if v.timestamp_ms < target {
                    // A pre-target frame (a keyframe-landing artefact) — discard it.
                    self.seek_discarded += 1;
                    if self.seek_discarded == MAX_SEEK_DISCARD_FRAMES && !self.is_trimmed() {
                        // Bound reached: deliver whatever comes next rather than spinning.
                        self.pending_video_target_ms = None;
                        self.seek_skipped = None;
                    } else {
                        self.seek_skipped = Some(v);
                    }
                    if let Some(slice_end) = slice_end {
                        // A long search that finds pictures is no stall.
                        self.stall_since = None;
                        if Instant::now() >= slice_end {
                            return Ok(FramePoll::NotReady);
                        }
                    }
                    continue;
                }
                self.pending_video_target_ms = None;
                let skipped = self.seek_skipped.take();
                // #376: the picture that stands at an item's start shows from
                // it. #378: a photo with none at or before it shows its first
                // one from there: Media Foundation ignores an MP4 edit list,
                // so a B-frame file's first picture comes late (2 s at 1 fps).
                let first = |v: &DecodedVideoFrame| self.is_still().then(|| v.clone());
                if self.part.is_some()
                    && v.timestamp_ms > target
                    && let Some(standing) = skipped.or_else(|| first(&v))
                {
                    self.start_between(target, v);
                    return Ok(FramePoll::Ready(Some(DecodedVideoFrame {
                        timestamp_ms: target,
                        ..standing
                    })));
                }
            }
            if self.late.line_ms.is_some_and(|line| v.timestamp_ms <= line) {
                // #318: older than the audio line the late steps carried.
                self.late_counts.1 += 1;
                continue;
            }
            self.late = LateRun::default();
            return Ok(FramePoll::Ready(Some(v)));
        }
    }
}

// ---------------------------------------------------------------------------
// Tests — cross-platform, use mock readers.
// ---------------------------------------------------------------------------

/// Whether a picture away for `away` ran past the stall bound (#318): only a
/// stall LONGER than the bound fails the song, never one exactly at it.
fn stall_over(away: Duration, limit: Duration) -> bool {
    away > limit
}

#[cfg(test)]
#[path = "split_sync_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "split_sync_tests_seek.rs"]
mod tests_seek;

#[cfg(test)]
#[path = "split_sync_tests_end.rs"]
mod tests_end;

#[cfg(test)]
#[path = "split_sync_tests_held.rs"]
mod tests_held;

#[cfg(test)]
#[path = "split_sync_tests_late.rs"]
mod tests_late;
