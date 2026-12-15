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
//! - an image: ONE picture fitted into 1920×1080, its aspect kept and
//!   NOTHING padded (#388: its bars are each output's fit, transparent on
//!   Spout and NDI; the engine places a photo whole on every target, so a
//!   portrait one is pillarboxed on `SP-program-MAX` as before, never
//!   cropped), in a clip of [`PICTURE_MS`] at 1 fps, and that second of
//!   silence (#378). Photos imported before keep their black-padded
//!   1920×1080 files and play as they did. The
//!   engine holds the picture for as long as it stands ([`STILL_MS`], or the
//!   slideshow's time a photo): an import takes about a second, where the
//!   2 h of encoded pictures it once made took 45-55 s on the box. Images
//!   made before keep their 2 h files and play the same way.
//!
//! Each fn only builds the argument list (pure, tested); the import runs it.

use std::ffi::OsString;
use std::path::Path;

use super::probe::{MediaKind, Probe};

/// How long a photo stands with the slideshow off, ms (2 h: until the next
/// tap, as the 2 h files made before #378 did).
pub const STILL_MS: u64 = 7_200_000;

/// The length of the clip a photo is made into, ms: one picture, one second
/// of silence (#378).
pub const PICTURE_MS: u64 = 1_000;

/// The loudness every presentation sound is brought to (as the songs').
pub const LOUDNORM: &str = "loudnorm=I=-14:TP=-1:LRA=11";

/// #388: a still scaled to fit 1920×1080, its aspect kept, both sides even
/// (4:2:0), square pixels, and no pad: the picture is the photo alone.
const SCALE_FIT: &str = "scale=1920:1080:force_original_aspect_ratio=decrease,\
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
            // #378: the first picture alone (a GIF's first too), at 1 fps,
            // so its clip says one second; the engine holds it. The import
            // reads the made file back and fails one with no picture.
            args.push("-i".into());
            args.push(input.into());
            args.extend(os(&["-vf", SCALE_FIT, "-frames:v", "1", "-r", "1"]));
            args.extend(os(&X264));
            args.extend(os(&["-tune", "stillimage"]));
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
            MediaKind::Image => PICTURE_MS,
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
