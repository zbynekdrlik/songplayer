//! #362: the ffmpeg argument lists of an upload's conversion.

use std::path::Path;

use super::{LOUDNORM, PICTURE_MS, STILL_MS, audio_args, has_audio, video_args};
use crate::presentation::probe::{MediaKind, Probe};

fn probe(kind: MediaKind, codec: Option<&str>, ms: Option<u64>) -> Probe {
    Probe {
        kind,
        video_codec: codec.map(str::to_string),
        duration_ms: ms,
        rotated: false,
    }
}

fn joined(args: Vec<std::ffi::OsString>) -> String {
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

const IN: &str = "/up/in.bin";
const OUT: &str = "/c/out";

#[test]
fn an_h264_video_is_copied_and_another_codec_transcoded() {
    let copy = joined(video_args(
        Path::new(IN),
        &probe(MediaKind::Video, Some("h264"), Some(5_000)),
        Path::new(OUT),
    ));
    assert_eq!(
        copy,
        "-nostdin -hide_banner -loglevel error -i /up/in.bin -map 0:v:0 -c:v copy -an -sn -dn -f mp4 -y /c/out"
    );
    let hevc = joined(video_args(
        Path::new(IN),
        &probe(MediaKind::Video, Some("hevc"), Some(5_000)),
        Path::new(OUT),
    ));
    assert!(
        hevc.contains("-map 0:v:0 -c:v libx264 -preset veryfast -crf 18 -pix_fmt yuv420p -an"),
        "{hevc}"
    );
    assert!(!hevc.contains("copy"));
}

/// #378: one picture at 1 fps, never 2 h of them (45-55 s an import on
/// the box). #388: fitted into 1920×1080 with no pad (its bars are the
/// outputs' own, transparent), both sides even.
#[test]
fn an_image_is_one_picture_fitted_into_1080p_with_no_pad() {
    let a = joined(video_args(
        Path::new(IN),
        &probe(MediaKind::Image, Some("png"), None),
        Path::new(OUT),
    ));
    assert_eq!(
        a,
        "-nostdin -hide_banner -loglevel error -i /up/in.bin -vf scale=1920:1080:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1,format=yuv420p -frames:v 1 -r 1 -c:v libx264 -preset veryfast -crf 18 -pix_fmt yuv420p -tune stillimage -an -sn -dn -f mp4 -y /c/out"
    );
    assert!(!a.contains("tpad") && !a.contains("7200"), "{a}");
    assert!(!a.contains("pad="), "#388: no baked bars: {a}");
    assert_eq!((STILL_MS, PICTURE_MS), (7_200_000, 1_000));
}

#[test]
fn an_audio_file_gets_a_black_picture_of_its_length() {
    let a = joined(video_args(
        Path::new(IN),
        &probe(MediaKind::Audio, None, Some(201_040)),
        Path::new(OUT),
    ));
    assert!(
        a.contains("-f lavfi -i color=c=black:s=1920x1080:r=25 -t 201.040 -c:v libx264"),
        "{a}"
    );
    assert!(
        !a.contains(IN),
        "the picture is made, the file is not read: {a}"
    );
    let unknown = joined(video_args(
        Path::new(IN),
        &probe(MediaKind::Audio, None, None),
        Path::new(OUT),
    ));
    assert!(unknown.contains("-t 7200.000"), "{unknown}");
}

#[test]
fn a_sound_is_normalised_into_48k_stereo_flac() {
    let a = joined(audio_args(
        Path::new(IN),
        &probe(MediaKind::Video, Some("h264"), Some(5_000)),
        true,
        Path::new(OUT),
    ));
    assert_eq!(
        a,
        format!(
            "-nostdin -hide_banner -loglevel error -i /up/in.bin -map 0:a:0 -vn -af {LOUDNORM} -ar 48000 -ac 2 -c:a flac -sample_fmt s32 -f flac -y /c/out"
        )
    );
    assert_eq!(LOUDNORM, "loudnorm=I=-14:TP=-1:LRA=11");
}

#[test]
fn no_sound_is_silence_as_long_as_the_picture() {
    let silent_video = joined(audio_args(
        Path::new(IN),
        &probe(MediaKind::Video, Some("h264"), Some(7_250)),
        false,
        Path::new(OUT),
    ));
    assert!(
        silent_video.contains("-f lavfi -i anullsrc=r=48000:cl=stereo -t 7.250 -ar 48000"),
        "{silent_video}"
    );
    let image = joined(audio_args(
        Path::new(IN),
        &probe(MediaKind::Image, Some("png"), Some(40)),
        false,
        Path::new(OUT),
    ));
    assert!(
        image.contains("-t 1.000 -ar"),
        "an image's silence is its clip's second (#378): {image}"
    );
}

#[test]
fn only_a_listed_audio_stream_counts_as_a_videos_sound() {
    let video = probe(MediaKind::Video, Some("h264"), None);
    assert!(has_audio(&video, "  Stream #0:1: Audio: aac, 48000 Hz"));
    assert!(!has_audio(
        &video,
        "  Stream #0:0: Video: h264\n  Audio: none in metadata"
    ));
    assert!(has_audio(&probe(MediaKind::Audio, None, None), ""));
    assert!(!has_audio(
        &probe(MediaKind::Image, Some("png"), None),
        "  Stream #0:1: Audio: aac"
    ));
}

#[test]
fn a_rotated_h264_video_is_transcoded_upright() {
    let mut rotated = probe(MediaKind::Video, Some("h264"), Some(5_000));
    rotated.rotated = true;
    let a = joined(video_args(Path::new(IN), &rotated, Path::new(OUT)));
    assert!(a.contains("-c:v libx264"), "{a}");
    assert!(!a.contains("copy"), "{a}");
}
