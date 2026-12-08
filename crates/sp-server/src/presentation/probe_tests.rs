//! #362: an upload's kind from ffmpeg's own description (real stderr shapes).

use super::{MediaKind, classify};

const PHONE_VIDEO: &str = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'IMG_0042.MOV':
  Metadata:
    major_brand     : qt
  Duration: 00:01:02.50, start: 0.000000, bitrate: 9321 kb/s
  Stream #0:0[0x1](und): Video: hevc (Main) (hvc1 / 0x31637668), yuv420p(tv, bt709), 1920x1080, 9000 kb/s, 29.98 fps, 30 tbr, 600 tbn (default)
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, stereo, fltp, 160 kb/s (default)
At least one output file must be specified";

const MP3_WITH_COVER: &str = "Input #0, mp3, from 'song.mp3':
  Duration: 00:03:21.04, start: 0.025057, bitrate: 320 kb/s
  Stream #0:0: Audio: mp3 (mp3float), 44100 Hz, stereo, fltp, 320 kb/s
  Stream #0:1: Video: mjpeg (Baseline), yuvj420p(pc, bt470bg/unknown/unknown), 500x500, 90k tbr, 90k tbn (attached pic)
At least one output file must be specified";

const PNG: &str = "Input #0, png_pipe, from 'slide.png':
  Duration: N/A, bitrate: N/A
  Stream #0:0: Video: png, rgba(pc, gbr/unknown/unknown), 1920x1080, 25 fps, 25 tbr, 25 tbn
At least one output file must be specified";

const JPEG: &str = "Input #0, image2, from 'photo.jpg':
  Duration: 00:00:00.04, start: 0.000000, bitrate: 512000 kb/s
  Stream #0:0: Video: mjpeg (Baseline), yuvj420p(pc, bt470bg/unknown/unknown), 4032x3024, 25 fps, 25 tbr, 25 tbn
At least one output file must be specified";

const NOT_MEDIA: &str =
    "[in#0 @ 0x55] Error opening input: Invalid data found when processing input
Error opening input file notes.txt.";

#[test]
fn a_phone_video_is_a_video_with_its_codec_and_length() {
    let p = classify(PHONE_VIDEO).unwrap();
    assert_eq!(p.kind, MediaKind::Video);
    assert_eq!(p.video_codec.as_deref(), Some("hevc"));
    assert_eq!(p.duration_ms, Some(62_500));
}

#[test]
fn an_mp3_with_a_cover_picture_is_audio() {
    let p = classify(MP3_WITH_COVER).unwrap();
    assert_eq!(p.kind, MediaKind::Audio);
    assert_eq!(p.video_codec, None);
    assert_eq!(p.duration_ms, Some(201_040));
}

#[test]
fn a_still_picture_is_an_image() {
    let png = classify(PNG).unwrap();
    assert_eq!((png.kind, png.duration_ms), (MediaKind::Image, None));
    assert_eq!(png.video_codec.as_deref(), Some("png"));
    assert_eq!(classify(JPEG).unwrap().kind, MediaKind::Image);
}

#[test]
fn a_picture_codec_with_sound_is_a_video() {
    let mjpeg_clip = format!("{JPEG}\n  Stream #0:1: Audio: pcm_s16le, 48000 Hz, stereo");
    assert_eq!(classify(&mjpeg_clip).unwrap().kind, MediaKind::Video);
}

#[test]
fn a_file_ffmpeg_cannot_read_is_refused() {
    assert_eq!(classify(NOT_MEDIA), None);
    assert_eq!(classify(""), None);
}

#[test]
fn a_duration_of_hours_counts_every_part() {
    let long = "  Duration: 02:03:04.56, start: 0.000000\n  Stream #0:0: Audio: flac, 48000 Hz";
    assert_eq!(
        classify(long).unwrap().duration_ms,
        Some((2 * 3600 + 3 * 60 + 4) * 1000 + 560)
    );
}

#[test]
fn the_kinds_are_the_v47_names() {
    let names = [MediaKind::Image, MediaKind::Video, MediaKind::Audio].map(MediaKind::as_str);
    assert_eq!(names, ["image", "video", "audio"]);
}

#[test]
fn an_animated_picture_is_a_video_and_a_rotation_is_named() {
    let gif = "  Duration: 00:00:03.20, start: 0.0\n  Stream #0:0: Video: gif, bgra, 480x270";
    assert_eq!(classify(gif).unwrap().kind, MediaKind::Video);
    let one_gif = "  Duration: 00:00:00.20, start: 0.0\n  Stream #0:0: Video: gif, bgra, 480x270";
    assert_eq!(
        classify(one_gif).unwrap().kind,
        MediaKind::Image,
        "200 ms is still one picture"
    );
    assert!(!classify(PHONE_VIDEO).unwrap().rotated);
    let upright = format!(
        "{PHONE_VIDEO}\n      Side data:\n        displaymatrix: rotation of -90.00 degrees"
    );
    assert!(classify(&upright).unwrap().rotated);
}

#[test]
fn an_iphone_heic_photo_is_an_image() {
    let heic = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'IMG_1.HEIC':\n  Duration: N/A, bitrate: N/A\n  Stream #0:0: Video: hevc (Main Still Picture), yuv420p, 512x512";
    assert_eq!(classify(heic).unwrap().kind, MediaKind::Image);
    assert_eq!(
        classify(PHONE_VIDEO).unwrap().kind,
        MediaKind::Video,
        "hevc with a length is a video"
    );
    let tagged = format!("{PHONE_VIDEO}\n    encoder: Lavf rotate-free");
    assert!(
        !classify(&tagged).unwrap().rotated,
        "the word alone is no rotation"
    );
}

#[test]
fn a_raw_hevc_video_and_a_silent_video_stay_videos() {
    let raw = "Input #0, hevc, from 'clip.hevc':\n  Duration: N/A, bitrate: N/A\n  Stream #0:0: Video: hevc (Main), yuv420p, 1920x1080, 25 fps";
    assert_eq!(
        classify(raw).unwrap().kind,
        MediaKind::Video,
        "no still-picture profile"
    );
    let silent =
        "  Duration: 00:00:05.00, start: 0.0\n  Stream #0:0: Video: hevc (Main), 1920x1080";
    assert_eq!(classify(silent).unwrap().kind, MediaKind::Video);
    let long_still =
        "  Duration: 00:00:05.00\n  Stream #0:0: Video: hevc (Main Still Picture), 512x512";
    assert_eq!(
        classify(long_still).unwrap().kind,
        MediaKind::Video,
        "five seconds is no one picture"
    );
}

#[test]
fn either_rotation_line_alone_names_a_rotation() {
    let matrix = format!("{PHONE_VIDEO}\n      Side data:\n        displaymatrix");
    assert!(classify(&matrix).unwrap().rotated);
    let words = format!("{PHONE_VIDEO}\n        rotation of 90.00 degrees");
    assert!(classify(&words).unwrap().rotated);
}

#[test]
fn a_video_after_another_stream_is_found() {
    let text = "  Duration: 00:00:05.00\n  Stream #0:0: Data: none (rtp / 0x20707472)\n  Stream #0:1: Video: h264 (High), 1920x1080";
    let p = classify(text).unwrap();
    assert_eq!(
        (p.kind, p.video_codec.as_deref()),
        (MediaKind::Video, Some("h264"))
    );
}
