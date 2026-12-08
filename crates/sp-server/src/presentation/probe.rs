//! #362: what an uploaded file IS, read from ffmpeg's own description of
//! its input (`ffmpeg -hide_banner -i <file>` writes it to stderr), never
//! from the file name or its extension.
//!
//! - an image: one video stream of a still-image codec, no audio, one
//!   picture long (no duration, or at most [`STILL_MAX_MS`]);
//! - a video: a video stream of any other codec (its audio optional);
//! - an audio file: no video stream but an audio one — a cover picture an
//!   MP3 carries (`(attached pic)`) is not a video;
//! - anything else (no stream ffmpeg can read) is refused.

/// The kind of an uploaded file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

impl MediaKind {
    /// The V47 `item_kind`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
        }
    }
}

/// What ffmpeg said about a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub kind: MediaKind,
    /// The first video stream's codec (`h264`, `png`, …), if any.
    pub video_codec: Option<String>,
    /// The duration, when ffmpeg names one (`Duration: 00:01:02.50`).
    pub duration_ms: Option<u64>,
    /// The picture carries a rotation (a phone held upright: ffmpeg names
    /// a `displaymatrix` / `rotate` side data).
    pub rotated: bool,
}

/// The longest file a still-image codec may last to count as ONE picture
/// (an animated GIF or an MJPEG clip is a video).
const STILL_MAX_MS: u64 = 200;

/// Codecs ffmpeg reports for a still picture.
const IMAGE_CODECS: [&str; 7] = ["png", "mjpeg", "webp", "bmp", "tiff", "hevc_image", "gif"];

/// A codec name from a stream line: the first word after `Video: `.
fn codec_after<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    let rest = &line[line.find(tag)? + tag.len()..];
    rest.split([' ', ',', '(']).next().filter(|c| !c.is_empty())
}

/// `Duration: HH:MM:SS.cc` → ms; `N/A` or no line = `None`.
fn duration_ms(text: &str) -> Option<u64> {
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with("Duration: "))?;
    let value = line.trim_start()["Duration: ".len()..].split(',').next()?;
    let mut parts = value.split(':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    let (h, m): (u64, u64) = (h.parse().ok()?, m.parse().ok()?);
    let s: f64 = s.parse().ok()?;
    Some((h * 3600 + m * 60) * 1000 + (s * 1000.0).round() as u64)
}

/// Read ffmpeg's description of an input; `None` = no stream it can play.
pub fn classify(ffmpeg_stderr: &str) -> Option<Probe> {
    let streams: Vec<&str> = ffmpeg_stderr
        .lines()
        .filter(|l| l.trim_start().starts_with("Stream #"))
        .collect();
    let video = streams
        .iter()
        .find(|l| l.contains("Video: ") && !l.contains("(attached pic)"));
    let audio = streams.iter().any(|l| l.contains("Audio: "));
    let video_codec = video
        .and_then(|l| codec_after(l, "Video: "))
        .map(str::to_string);
    let duration = duration_ms(ffmpeg_stderr);
    let one_picture = duration.is_none_or(|ms| ms <= STILL_MAX_MS);
    let still_picture = video.is_some_and(|l| l.contains("Still Picture"));
    let kind = match (&video_codec, audio) {
        (Some(codec), false) if IMAGE_CODECS.contains(&codec.as_str()) && one_picture => {
            MediaKind::Image
        }
        // An iPhone HEIC photo is HEVC's still-picture profile (a raw .hevc
        // video stream reads `Duration: N/A` too, so never the duration
        // alone).
        (Some(codec), false) if codec == "hevc" && still_picture && one_picture => MediaKind::Image,
        (Some(_), _) => MediaKind::Video,
        (None, true) => MediaKind::Audio,
        (None, false) => return None,
    };
    Some(Probe {
        kind,
        video_codec,
        duration_ms: duration,
        rotated: ffmpeg_stderr.contains("displaymatrix") || ffmpeg_stderr.contains("rotation of"),
    })
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
