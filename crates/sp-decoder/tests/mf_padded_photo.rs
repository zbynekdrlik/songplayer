//! #388 review item 3: since #388 a presentation photo is imported at its
//! own aspect, so its width is often no multiple of 16 (3001×4003 →
//! 810×1080, coded 816×1088). Media Foundation's software H.264 decoder
//! pads its output to whole macroblocks and turns its current type to the
//! padded size at the first picture (CI run 39081688670: 160×120 →
//! 160×128, the native aperture shown). The software reader must hand over
//! the photo's VISIBLE picture, its own size, every byte the decoder's:
//! never the padding columns or rows (a strip of picture the photo does not
//! have, its aspect off), never a chroma plane read from the wrong offset
//! (a sheared or green picture).
//!
//! The fixture (`fixtures/regen.sh`) is a 202×120 photo made as the import
//! makes one (one picture, 1 fps, libx264 stillimage): 13 macroblocks
//! across (208 coded columns), 8 rows of them (128 coded rows). Its
//! expected bytes are ffmpeg's decode of the same file (H.264 decoding is
//! exact), so a wrong size, stride, chroma offset or edge fails. Windows
//! only (Media Foundation); a failed open or decode FAILS here.

#![cfg(windows)]

use std::io::Write;

use sp_decoder::{DecodedVideoFrame, MediaFoundationVideoReader, VideoStream};

const W: usize = 202;
const H: usize = 120;

fn fixture() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("photo_202x120.mp4")
}

/// The picture's visible `W`×`H` NV12 bytes, read through its own stride
/// and height: Y rows, then the UV rows from `stride × height`.
fn visible(frame: &DecodedVideoFrame) -> Vec<u8> {
    let stride = frame.stride as usize;
    let rows = frame.height as usize;
    let mut out = Vec::with_capacity(W * H * 3 / 2);
    for y in 0..H {
        out.extend_from_slice(&frame.data[y * stride..y * stride + W]);
    }
    for y in 0..H / 2 {
        let at = stride * rows + y * stride;
        out.extend_from_slice(&frame.data[at..at + W]);
    }
    out
}

#[test]
fn a_photo_of_a_width_no_multiple_of_16_decodes_at_its_own_size_and_bytes() {
    let mut reader = MediaFoundationVideoReader::open(&fixture()).expect("the photo opens");
    let frame = reader
        .next_frame()
        .expect("the photo decodes")
        .expect("its one picture");
    // Past libtest's capture: every CI log shows what the runner did.
    let _ = writeln!(
        std::io::stderr(),
        "#388 padded photo: picture {}x{} stride {} bytes {} (reader {}x{})",
        frame.width,
        frame.height,
        frame.stride,
        frame.data.len(),
        reader.width(),
        reader.height()
    );
    assert_eq!(
        (frame.width, frame.height),
        (W as u32, H as u32),
        "the photo's own size, never the decoder's padded one"
    );
    let stride = frame.stride as usize;
    assert!(stride >= W, "stride {stride}");
    assert!(
        frame.data.len() >= stride * (H + H / 2),
        "a whole NV12 picture: {} bytes, stride {stride}",
        frame.data.len()
    );
    let want: &[u8] = include_bytes!("fixtures/photo_202x120.nv12");
    assert_eq!(want.len(), W * H * 3 / 2);
    let got = visible(&frame);
    let first = got.iter().zip(want).position(|(a, b)| a != b);
    let place = first.map(|i| match i < W * H {
        true => format!("luma row {}, column {}", i / W, i % W),
        false => format!("chroma row {}, byte {}", (i - W * H) / W, (i - W * H) % W),
    });
    assert_eq!(place, None, "the decoder's exact bytes");
    // The edges in particular: the last column of every luma row and the
    // last U/V pair of every chroma row are the photo's own.
    for y in 0..H {
        assert_eq!(got[y * W + W - 1], want[y * W + W - 1], "luma row {y}");
    }
    assert!(
        reader.next_frame().expect("the end").is_none(),
        "one picture"
    );
}
