//! #360: decoding an H.264 elementary stream one access unit at a time — the
//! notebook screen share's picture (`sp-server` `screen_share`).
//!
//! [`H264Decoder`] is the seam: on Windows [`open_h264_decoder`] gives Media
//! Foundation's own H.264 decoder MFT (`CLSID_MSH264DecoderMFT`, low-latency
//! mode, NV12 out; `h264_mft.rs`); elsewhere it refuses, and the server's
//! tests drive a fake. The pure parts the MFT glue needs — the visible
//! picture out of a decoder's padded surface, the display aperture — live
//! here, Linux-tested.

/// One decoded picture: NV12 at its VISIBLE size (the decoder's 16-row
/// padding cut off), stamped with the sample time it was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedPicture {
    pub nv12: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub ts_100ns: i64,
}

/// An H.264 decoder fed one Annex B access unit at a time.
pub trait H264Decoder: Send {
    /// Decode `au` stamped `ts_100ns`: the pictures it gave (none while the
    /// decoder still fills its pipeline; low-latency mode gives one per
    /// unit).
    fn decode(&mut self, au: &[u8], ts_100ns: i64) -> Result<Vec<DecodedPicture>, String>;
}

/// The platform's H.264 decoder: Media Foundation's MFT on Windows (the
/// calling thread is set up for COM + Media Foundation); `Err` elsewhere.
pub fn open_h264_decoder() -> Result<Box<dyn H264Decoder>, String> {
    #[cfg(windows)]
    {
        h264_mft::MftDecoder::open().map(|d| Box::new(d) as Box<dyn H264Decoder>)
    }
    #[cfg(not(windows))]
    {
        Err("no H.264 decoder off Windows".to_string())
    }
}

/// The visible `width × height` NV12 picture out of a decoder's contiguous
/// surface: a luma plane of `rows` rows `stride` bytes apart, then the
/// interleaved chroma plane of `rows / 2` rows at the same stride. `None`
/// when the sizes do not fit the surface (odd, zero, wider than the stride,
/// taller than the rows, or a buffer shorter than both planes).
pub fn visible_nv12(
    src: &[u8],
    stride: usize,
    rows: usize,
    width: usize,
    height: usize,
) -> Option<Vec<u8>> {
    if width == 0
        || height == 0
        || width % 2 == 1
        || height % 2 == 1
        || width > stride
        || height > rows
        || src.len() < stride * rows + stride * (rows / 2)
    {
        return None;
    }
    let mut out = Vec::with_capacity(width * height * 3 / 2);
    for y in 0..height {
        out.extend_from_slice(&src[y * stride..y * stride + width]);
    }
    let chroma = stride * rows;
    for y in 0..height / 2 {
        let at = chroma + y * stride;
        out.extend_from_slice(&src[at..at + width]);
    }
    Some(out)
}

/// The size of an `MF_MT_MINIMUM_DISPLAY_APERTURE` blob (an `MFVideoArea`:
/// two `MFOffset`s of 4 bytes, then a `SIZE` of two `i32`), when it starts at
/// the origin with a positive size; `None` otherwise.
pub fn aperture_size(blob: &[u8]) -> Option<(u32, u32)> {
    if blob.len() < 16 {
        return None;
    }
    let word = |at: usize| i32::from_le_bytes([blob[at], blob[at + 1], blob[at + 2], blob[at + 3]]);
    let (offset_x, offset_y) = (word(0), word(4));
    let (cx, cy) = (word(8), word(12));
    if offset_x != 0 || offset_y != 0 || cx <= 0 || cy <= 0 {
        return None;
    }
    Some((cx as u32, cy as u32))
}

#[cfg(windows)]
#[path = "h264_mft.rs"]
mod h264_mft;

#[cfg(test)]
#[path = "h264_tests.rs"]
mod tests;
