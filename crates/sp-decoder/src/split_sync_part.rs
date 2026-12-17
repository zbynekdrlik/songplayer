//! #376: a presentation item in the decoder: it ends at its end point as if
//! its file ended there, and its picture and sound fade in and out together.
//!
//! Only a decoder given a part ([`SplitSyncedDecoder::set_part`]) does any of
//! this; a song's pictures and samples pass untouched.
//!
//! **The end point**, while it is armed (`Trim::end_from` the position the
//! item plays from):
//!
//! - the first picture at or past it is the video's end, and the sound is cut
//!   at its sample, so the item ends down the natural path (the queue drains,
//!   the sound plays out);
//! - [`SplitSyncedDecoder::video_duration_ms`] is the end point, so #277
//!   measures an early end against it.
//!
//! - #277 asks [`SplitSyncedDecoder::reached_end_point`] first: an item that
//!   got there is over, however far back its last picture was.
//!
//! An item with a point set also never plays on from a picture before a
//! seek's target: `MAX_SEEK_DISCARD_FRAMES` and the 15 s stall bound do not
//! end a search that still finds pictures; the file's end does.
//!
//! - a picture that stood when the end point came is held to it
//!   ([`SplitSyncedDecoder::next_held`]), past #257's 15 s and past the
//!   sound's own end too.
//!
//! **A picture stands until the next one.** Uploads keep the frame times they
//! came with, and a recording of a slide may have one picture a minute. So
//! the first picture after a start or a seek is the one that stands at the
//! target, at the target's time (the sound starts with it, whatever the frame
//! grid), and one that stays over [`STANDS_AFTER_MS`] goes out again in steps
//! with its sound ([`Synced::Stands`](super::Synced::Stands)).
//!
//! **The fade** is `Part::gain` of the media position: each sample's here, each
//! picture's in the paced producer ([`SplitSyncedDecoder::gain_at`], the
//! picture's `Part::picture_gain`: no fade-out for an item that holds its end,
//! #392 gap 5), which keeps the whole picture to hold. Into an end point the sound fades over
//! [`EDGE_FADE_MS`] at least: a cut in the middle of a sound is a click. The
//! same edge where it starts is the pacer's, which knows the first sample that
//! really goes out (`Pacer::set_cut_edge`).

use std::time::{Duration, Instant};

use sp_core::presentation_trim::Part;

use super::{AUDIO_PAST_VIDEO_MAX_MS, SplitSyncedDecoder, held_offset_ms, held_rate};
use crate::error::DecoderError;
use crate::types::{DecodedAudioFrame, DecodedVideoFrame};

/// How long the sound fades at a cut inside the file, at least.
pub const EDGE_FADE_MS: u64 = 10;

/// A picture that stays longer than this stands: it goes out again in steps,
/// each with its own sound. Handed out with the next picture, the sound of a
/// long gap overflows the pacer's 2 s of it.
pub const STANDS_AFTER_MS: u64 = 500;

/// An item being played.
#[derive(Debug)]
pub(super) struct Playing {
    part: Part,
    /// Where the file itself ends: the later of its sound and its picture,
    /// as far as the held picture carries the sound.
    file_end_ms: u64,
    /// Where the item plays from since its start or its last seek.
    from_ms: u64,
    /// A picture at or past the armed end point came: the item is over.
    reached_end: bool,
    /// The next picture, read and not handed out yet: the one before it
    /// stands until its time.
    ahead: Option<DecodedVideoFrame>,
    /// Steps of the standing picture handed out, from this time (ms).
    standing: Option<(u64, u64)>,
    /// The sample the next chunk starts at, counted on from the last one: a
    /// chunk's own time is rounded down to a ms. A chunk more than that away
    /// (a hole in the sound) counts from its own time again.
    next_sample: Option<u64>,
}

impl Playing {
    /// The end point, while it ends this play.
    fn end_ms(&self) -> Option<u64> {
        self.part.trim.end_from(self.from_ms)
    }

    /// The fade's gain at `at_ms`.
    fn gain(&self, at_ms: f64) -> f32 {
        self.part.gain(at_ms, self.from_ms, self.file_end_ms)
    }

    /// `chunk` up to the end point, faded; `None` when it lies past it.
    fn sound(&mut self, mut chunk: DecodedAudioFrame) -> Option<DecodedAudioFrame> {
        let rate = u64::from(chunk.sample_rate);
        let channels = chunk.channels as usize;
        let sample_at = |ms: u64| ms * rate / 1000;
        let stamped = sample_at(chunk.timestamp_ms);
        let first = self
            .next_sample
            .filter(|counted| counted.abs_diff(stamped) <= sample_at(1))
            .unwrap_or(stamped);
        self.next_sample = Some(first + (chunk.data.len() / channels) as u64);
        let end = self.end_ms().map(sample_at);
        if let Some(end) = end {
            let keep = end.saturating_sub(first) as usize;
            chunk.data.truncate(keep * channels);
            if chunk.data.is_empty() {
                return None;
            }
        }
        let edge = sample_at(EDGE_FADE_MS);
        for (at, frame) in (first..).zip(chunk.data.chunks_mut(channels)) {
            let left = end.map_or(edge, |end| end - at);
            let cut = left.min(edge) as f32 / edge as f32;
            let gain = self.gain(at as f64 * 1000.0 / rate as f64).min(cut);
            for sample in frame {
                *sample *= gain; // exactly 1.0 outside the fades
            }
        }
        Some(chunk)
    }
}

impl SplitSyncedDecoder {
    /// Play this file as the presentation item `part` (#376): called once,
    /// before the start seek. #378: it starts at 0 until a seek says
    /// otherwise, so a first picture past 0 stands from 0.
    pub fn set_part(&mut self, part: Part) {
        self.pending_video_target_ms = Some(0);
        let (video, audio) = (self.video.duration_ms(), self.duration_ms);
        let longest = match video {
            0 => audio,
            video => audio.clamp(video, video + AUDIO_PAST_VIDEO_MAX_MS),
        };
        self.part = Some(Playing {
            part,
            file_end_ms: longest,
            from_ms: 0,
            reached_end: false,
            ahead: None,
            standing: None,
            next_sample: None,
        });
    }

    /// The fade's gain of the PICTURE at `at_ms` (#376); 1 for a song. An
    /// item whose end holds its last picture never fades it out
    /// (`Part::picture_gain`, #392 gap 5): its sound does.
    pub fn gain_at(&self, at_ms: u64) -> f32 {
        self.part.as_ref().map_or(1.0, |p| {
            p.part.picture_gain(at_ms as f64, p.from_ms, p.file_end_ms)
        })
    }

    /// The item plays on from `position_ms`.
    pub(super) fn part_seeked(&mut self, position_ms: u64) {
        if let Some(playing) = &mut self.part {
            playing.from_ms = position_ms;
            playing.reached_end = false;
            playing.ahead = None;
            playing.standing = None;
            playing.next_sample = None;
        }
    }

    /// Whether the item is a photo that stands (#378, `Part::still`; #388:
    /// the producer marks its picture to be placed whole on every target).
    pub fn is_still(&self) -> bool {
        self.part.as_ref().is_some_and(|p| p.part.still)
    }

    /// #392 gap 3: how the item's pictures are placed on every output
    /// (`Part::place`); a song's (no part) is each target's own rule.
    pub fn place(&self) -> sp_core::fit::Place {
        self.part.as_ref().map(|p| p.part.place).unwrap_or_default()
    }

    /// Whether a point is set.
    pub(super) fn is_trimmed(&self) -> bool {
        self.part.as_ref().is_some_and(|p| !p.part.trim.is_whole())
    }

    /// The armed end point.
    pub(super) fn end_point_ms(&self) -> Option<u64> {
        self.part.as_ref().and_then(Playing::end_ms)
    }

    /// Whether a picture at `at_ms` lies at or past the armed end point; the
    /// first one that does ends the item
    /// ([`reached_end_point`](Self::reached_end_point)).
    pub(super) fn is_past_end_point(&mut self, at_ms: u64) -> bool {
        let past = self.end_point_ms().is_some_and(|end| at_ms >= end);
        if let Some(playing) = &mut self.part {
            playing.reached_end |= past;
        }
        past
    }

    /// The video ended at the item's end point since its start or its last
    /// seek (#376), not at the file's own last picture.
    pub fn reached_end_point(&self) -> bool {
        self.part.as_ref().is_some_and(|p| p.reached_end)
    }

    /// Where an item's held picture ends (`None`: a song): the end point once
    /// a picture past it came (the file goes on there, however far it is),
    /// else the file's own end, or an end point before that. #378: a photo's
    /// picture stands to its end point wherever its file ends.
    pub(super) fn item_end_ms(&self) -> Option<u64> {
        let playing = self.part.as_ref()?;
        let end = playing.end_ms();
        // A photo with no armed end point (played from past it) ends with
        // its file, never holds for ever.
        let stands = playing.part.still && end.is_some();
        let file_end = match playing.reached_end || stands {
            true => u64::MAX,
            false => playing.file_end_ms,
        };
        Some(end.unwrap_or(u64::MAX).min(file_end))
    }

    /// When one look at an item's fast-forward ends: `wait` from now (`None`
    /// with no wait, and for a song, which never stops in the middle of it).
    pub(super) fn search_slice_end(&self, wait: Option<Duration>) -> Option<Instant> {
        self.part.as_ref()?;
        Instant::now().checked_add(wait?)
    }

    /// Keep `video` for later: the picture before it stands until its time.
    pub(super) fn set_ahead(&mut self, video: DecodedVideoFrame) {
        if let Some(playing) = &mut self.part {
            playing.ahead = Some(video);
        }
    }

    /// The item plays from `target_ms`, before its next picture `next`: kept
    /// for later. #381: when the one on screen stands, its steps count to
    /// `next`, so they lie on the grid with it.
    pub(super) fn start_between(&mut self, target_ms: u64, next: DecodedVideoFrame) {
        let rate = self.video.frame_rate();
        let (num, den) = held_rate(rate);
        let until = next.timestamp_ms;
        let gap = until - target_ms;
        let from = until.saturating_sub(held_offset_ms((gap * num).div_ceil(1000 * den), rate));
        self.set_ahead(next);
        if let Some(playing) = &mut self.part {
            playing.standing = (gap > STANDS_AFTER_MS).then_some((from, 0));
        }
    }

    /// The picture kept, once nothing stands before it any more.
    pub(super) fn take_ahead(&mut self) -> Option<DecodedVideoFrame> {
        let playing = self.part.as_mut()?;
        playing.standing = None;
        playing.ahead.take()
    }

    /// The time (ms) of the next picture, once it is read: after a start or a
    /// seek between two pictures, with the first one (#381).
    pub fn next_picture_ms(&self) -> Option<u64> {
        let ahead = self.part.as_ref()?.ahead.as_ref()?;
        Some(ahead.timestamp_ms)
    }

    /// Whether the last picture handed out stands before `video` (over
    /// [`STANDS_AFTER_MS`]).
    pub(super) fn stands_before(&self, video: &DecodedVideoFrame) -> bool {
        let last = self.held.late_ms.or(self.held.last_frame_ms);
        self.part.is_some() && last.is_some_and(|last| video.timestamp_ms > last + STANDS_AFTER_MS)
    }

    /// The next step of a picture that stands: its time, on the cadence the
    /// held tail uses (#257), and the sound up to it plus the lead. `None`
    /// when none stands, and once the next picture is due.
    pub(super) fn next_standing(
        &mut self,
    ) -> Result<Option<(u64, Vec<DecodedAudioFrame>)>, DecoderError> {
        let Some(ahead) = self.part.as_ref().and_then(|p| p.ahead.as_ref()) else {
            return Ok(None);
        };
        let until = ahead.timestamp_ms;
        let standing = self.part.as_ref().and_then(|p| p.standing);
        let (from, steps) = match standing {
            Some(standing) => standing,
            None if self.stands_before(ahead) => {
                let last = self.held.late_ms.or(self.held.last_frame_ms);
                (last.unwrap_or(until), 0)
            }
            None => return Ok(None),
        };
        // The step counter moves by methods, never `+`: its `+` -> `*` mutant
        // left `steps` where it was, so the same step came back for ever and
        // took the CI runner down (run 48669799729, shard 92/94, no log).
        let k = steps.saturating_add(1);
        let at_ms = from + held_offset_ms(k, self.video.frame_rate()).max(k);
        if at_ms >= until {
            return Ok(None);
        }
        if let Some(playing) = &mut self.part {
            playing.standing = Some((from, k));
        }
        // Whatever comes next goes on from here, never back before it.
        self.held.late_ms = Some(at_ms);
        // A method, not `+`: the `+` -> `*` mutant of this sum took a CI
        // runner down in every shard it was in (runs 48632178234, 48648694881,
        // 48661477081), with no log; on dev1 it was caught in 10 s.
        let audio = self.take_audio_until(at_ms.saturating_add(self.audio_lead_ms))?;
        Ok(Some((at_ms, audio)))
    }

    /// The next chunk of the song's sound, `None` at its end (an item's armed
    /// end point's).
    pub(super) fn next_chunk(&mut self) -> Result<Option<DecodedAudioFrame>, DecoderError> {
        let chunk = self.audio.next_samples()?;
        Ok(match &mut self.part {
            Some(playing) => chunk.and_then(|c| playing.sound(c)),
            None => chunk,
        })
    }
}

#[cfg(test)]
#[path = "split_sync_tests_part.rs"]
mod tests;

#[cfg(test)]
#[path = "split_sync_tests_still.rs"]
mod tests_still;
