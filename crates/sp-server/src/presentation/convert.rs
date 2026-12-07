//! #362: the ffmpeg runs that turn an uploaded file into the split layout
//! every SongPlayer item plays from (`<name>_video.mp4` + `<name>_audio.flac`,
//! the Media Foundation reader + the FLAC reader).
//!
//! - a video: its first video stream COPIED when it is H.264 with no
//!   rotation (Media Foundation reads it everywhere), else one H.264
//!   transcode (ffmpeg turns a phone's rotated picture upright); its first
//!   audio stream loudness-normalised (−14 LUFS, as every song) into FLAC,
//!   or silence of its length when it has none;
//! - an audio file: the same FLAC, with a black 1920×1080 picture of its
//!   length (25 fps), so the pipeline plays it like any video;
//! - an image: a still clip of [`STILL_MS`] (2 h) at 1920×1080 (aspect
//!   kept, black bars), ONE picture a second with a key picture every
//!   minute (a few MB, encoded in seconds; the program repeats each picture
//!   at its own rate), and silence of the same length — so it stays on
//!   until the next click.
//!
//! Each fn only builds the argument list (pure, tested); the import runs it.

use std::ffi::OsString;
use std::path::Path;

use super::probe::{MediaKind, Probe};

/// The length of an image's still clip, ms (2 h).
pub const STILL_MS: u64 = 7_200_000;

/// The loudness every presentation sound is brought to (as the songs').
pub const LOUDNORM: &str = "loudnorm=I=-14:TP=-1:LRA=11";

/// The picture a still or an audio file is drawn into.
const SCALE_PAD: &str = "scale=1920:1080:force_original_aspect_ratio=decrease,\
pad=1920:1080:(ow-iw)/2:(oh-ih)/2:black,format=yuv420p";

fn os(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

fn start() -> Vec<OsString> {
    os(&["-nostdin", "-hide_banner", "-loglevel", "error"])
}

fn seconds(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

/// The H.264 encode used wherever the picture is made or re-made.
const X264: [&str; 8] = [
    "-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p",
];

/// The video sidecar's ffmpeg run for `input` (what [`Probe`] said it is).
pub fn video_args(input: &Path, probe: &Probe, out: &Path) -> Vec<OsString> {
    let mut args = start();
    match probe.kind {
        MediaKind::Video => {
            args.push("-i".into());
            args.push(input.into());
            args.extend(os(&["-map", "0:v:0"]));
            // A copy keeps a phone's rotation tag, which Media Foundation
            // does not apply; a transcode turns the picture upright.
            if probe.video_codec.as_deref() == Some("h264") && !probe.rotated {
                args.extend(os(&["-c:v", "copy"]));
            } else {
                args.extend(os(&X264));
            }
        }
        MediaKind::Image => {
            // `-loop 1` is image2's alone (a GIF has none): hold the first
            // picture with `tpad` instead, which takes any input — BEFORE
            // `fps`: with one input picture `fps=1` first emits nothing at
            // the end of the file, `tpad` then has nothing to clone, and
            // ffmpeg writes a file with no picture and exits 0 (measured,
            // ffmpeg 6.1: 262 bytes; this order: 60 pictures in 60 s).
            args.push("-i".into());
            args.push(input.into());
            let hold = format!(
                "{SCALE_PAD},tpad=stop_mode=clone:stop_duration={},fps=1",
                seconds(STILL_MS)
            );
            args.extend(os(&["-t", &seconds(STILL_MS), "-vf", &hold, "-r", "1"]));
            args.extend(os(&X264));
            args.extend(os(&["-tune", "stillimage", "-g", "60"]));
        }
        MediaKind::Audio => {
            let length = seconds(probe.duration_ms.unwrap_or(STILL_MS));
            args.extend(os(&["-f", "lavfi", "-i", "color=c=black:s=1920x1080:r=25"]));
            args.extend(os(&["-t", &length]));
            args.extend(os(&X264));
        }
    }
    args.extend(os(&["-an", "-sn", "-dn", "-f", "mp4", "-y"]));
    args.push(out.into());
    args
}

/// The audio sidecar's ffmpeg run: the first audio stream normalised, or
/// silence as long as the picture when the file has no sound.
pub fn audio_args(input: &Path, probe: &Probe, has_audio: bool, out: &Path) -> Vec<OsString> {
    let mut args = start();
    if has_audio {
        args.push("-i".into());
        args.push(input.into());
        args.extend(os(&["-map", "0:a:0", "-vn", "-af", LOUDNORM]));
    } else {
        let length = match probe.kind {
            MediaKind::Image => STILL_MS,
            _ => probe.duration_ms.unwrap_or(STILL_MS),
        };
        args.extend(os(&["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"]));
        args.extend(os(&["-t", &seconds(length)]));
    }
    args.extend(os(&[
        "-ar",
        "48000",
        "-ac",
        "2",
        "-c:a",
        "flac",
        "-sample_fmt",
        "s32",
        "-f",
        "flac",
        "-y",
    ]));
    args.push(out.into());
    args
}

/// Whether the upload has a sound of its own (an image never; an audio file
/// always; a video when ffmpeg listed an audio stream).
pub fn has_audio(probe: &Probe, ffmpeg_stderr: &str) -> bool {
    match probe.kind {
        MediaKind::Image => false,
        MediaKind::Audio => true,
        MediaKind::Video => ffmpeg_stderr
            .lines()
            .any(|l| l.trim_start().starts_with("Stream #") && l.contains("Audio: ")),
    }
}

#[cfg(test)]
#[path = "convert_tests.rs"]
mod tests;
