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
//! **The fade** is `Part::gain` of the media position: each picture's own
//! time ([`super::super::nv12_fade`], in the decoded buffer) and each
//! sample's. Where the sound is cut inside the file (a seek, a resume, an end
//! point), it also fades over [`EDGE_FADE_MS`] at least: a cut in the middle
//! of a sound is a click.

use sp_core::presentation_trim::Part;

use super::{AUDIO_PAST_VIDEO_MAX_MS, SplitSyncedDecoder};
use crate::error::DecoderError;
use crate::nv12_fade::fade_nv12;
use crate::types::{DecodedAudioFrame, DecodedVideoFrame};

/// How long the sound fades at a cut inside the file, at least.
pub const EDGE_FADE_MS: u64 = 10;

/// An item being played.
#[derive(Debug, Clone, Copy)]
pub(super) struct Playing {
    part: Part,
    /// Where the file itself ends: the later of its sound and its picture,
    /// as far as the held picture carries the sound.
    file_end_ms: u64,
    /// Where the item plays from since its start or its last seek.
    from_ms: u64,
    /// A picture at or past the armed end point came: the item is over.
    reached_end: bool,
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
        // A play from the file's own start was not cut there.
        let from = (self.from_ms > 0).then(|| sample_at(self.from_ms));
        for (at, frame) in (first..).zip(chunk.data.chunks_mut(channels)) {
            let into = from.map_or(edge, |from| at.saturating_sub(from));
            let left = end.map_or(edge, |end| end - at);
            let cut = into.min(left).min(edge) as f32 / edge as f32;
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
    /// before the start seek.
    pub fn set_part(&mut self, part: Part) {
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
            next_sample: None,
        });
    }

    /// The fade's gain at `at_ms` (#376); 1 for a song.
    pub fn gain_at(&self, at_ms: u64) -> f32 {
        self.part.map_or(1.0, |p| p.gain(at_ms as f64))
    }

    /// The item plays on from `position_ms`.
    pub(super) fn part_seeked(&mut self, position_ms: u64) {
        if let Some(playing) = &mut self.part {
            playing.from_ms = position_ms;
            playing.reached_end = false;
            playing.next_sample = None;
        }
    }

    /// Whether a point is set.
    pub(super) fn is_trimmed(&self) -> bool {
        self.part.is_some_and(|p| !p.part.trim.is_whole())
    }

    /// The armed end point.
    pub(super) fn end_point_ms(&self) -> Option<u64> {
        self.part.and_then(|p| p.end_ms())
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
        self.part.is_some_and(|p| p.reached_end)
    }

    /// `video` at its fade's gain.
    pub(super) fn fade_picture(&self, video: &mut DecodedVideoFrame) {
        let gain = self.gain_at(video.timestamp_ms);
        let luma = (video.stride * video.height) as usize;
        fade_nv12(&mut video.data, luma, gain);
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
