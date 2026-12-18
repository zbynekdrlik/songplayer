//! FFI types for the NDI SDK sender API.
//!
//! These are `#[repr(C)]` structs matching the NDI SDK C headers.
//! They compile on any platform — no link-time NDI dependency.

use std::ffi::c_char;

// ---------------------------------------------------------------------------
// Opaque handle
// ---------------------------------------------------------------------------

/// Opaque handle returned by `NDIlib_send_create`.
#[allow(non_camel_case_types)]
pub enum NDIlib_send_instance_t {}

// ---------------------------------------------------------------------------
// FourCC types
// ---------------------------------------------------------------------------

/// Video FourCC pixel format identifiers.
///
/// Values are `NDI_LIB_FOURCC(ch0,ch1,ch2,ch3) = ch0 | (ch1<<8) | (ch2<<16) | (ch3<<24)`
/// so on little-endian the bytes in memory literally spell the ASCII chars.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FourCCVideoType {
    /// BGRA 8-bit per channel. `'B','G','R','A'`.
    BGRA = 0x4152_4742,
    /// NV12 planar luma + interleaved chroma (semi-planar). `'N','V','1','2'`.
    NV12 = 0x3231_564E,
    /// #279 P1b: UYVY packed 4:2:2, `U Y0 V Y1` per pixel pair. `'U','Y','V','Y'`
    /// (the receive side's `receive::FOURCC_UYVY`).
    UYVY = 0x5956_5955,
    /// #388: UYVA, 4:2:2:4 — a UYVY plane (`height` rows of `stride` bytes)
    /// followed at `p_data + stride · height` by an 8-bit alpha plane of
    /// `height` rows of `stride / 2` bytes, one byte a pixel, full range,
    /// not premultiplied (NDI SDK, "Frame types"). `'U','Y','V','A'` (the
    /// receive side's `receive::FOURCC_UYVA`).
    UYVA = 0x4156_5955,
}

/// Audio FourCC format identifiers.
///
/// Only FLTP is defined by the NDI SDK v6. See `NDIlib_FourCC_audio_type_e`
/// in `Processing.NDI.structs.h`.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FourCCAudioType {
    /// Planar 32-bit float. `'F','L','T','p'`.
    /// Must specify `channel_stride_in_bytes = no_samples * 4`.
    FLTP = 0x7054_4C46,
}

/// High-level pixel format tag on `sp_ndi::VideoFrame`.
///
/// Used by callers to tell the NDI sender which FourCC and stride semantics
/// to apply to the raw bytes in the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// BGRA 8-bit per channel, `stride = width * 4`.
    Bgra,
    /// NV12 semi-planar, `stride = y_plane_row_bytes` (usually `= width`).
    /// Data layout: Y plane of `height` rows, then UV plane of `height/2` rows.
    /// Total bytes: `width * height * 3 / 2`.
    Nv12,
    /// #388: UYVA, `stride = width * 2`: the UYVY plane, then the alpha
    /// plane, `width` bytes a row (`stride / 2`), `width · height · 3` bytes
    /// in all: what `SP-program` sends, its bars transparent.
    Uyva,
    /// #407: UYVY, `stride = width * 2`, `height` rows: a UYVA buffer sent
    /// as its first plane only (the alpha plane after it is never read),
    /// while `SP-program`'s in-memory alpha switch is off — a measurement
    /// of what the alpha costs on the wire.
    Uyvy,
}

impl PixelFormat {
    /// The FourCC NDI is told for this format.
    pub fn four_cc(self) -> FourCCVideoType {
        match self {
            PixelFormat::Bgra => FourCCVideoType::BGRA,
            PixelFormat::Nv12 => FourCCVideoType::NV12,
            PixelFormat::Uyva => FourCCVideoType::UYVA,
            PixelFormat::Uyvy => FourCCVideoType::UYVY,
        }
    }
}

// ---------------------------------------------------------------------------
// Frame format
// ---------------------------------------------------------------------------

/// Frame format type constants.
pub const FRAME_FORMAT_PROGRESSIVE: i32 = 1;

/// Synthesized timecode — NDI generates timestamps automatically.
pub const NDI_SEND_TIMECODE_SYNTHESIZE: i64 = i64::MAX;

// ---------------------------------------------------------------------------
// Sender creation descriptor
// ---------------------------------------------------------------------------

/// Passed to `NDIlib_send_create` to configure a new sender instance.
#[repr(C)]
#[derive(Debug)]
#[allow(non_camel_case_types)]
pub struct NDIlib_send_create_t {
    /// Name of this NDI source on the network (UTF-8, null-terminated).
    pub p_ndi_name: *const c_char,
    /// Comma-separated group list, or null for the default group.
    pub p_groups: *const c_char,
    /// If true, `send_send_video_v2` blocks to pace output at the declared frame rate.
    pub clock_video: bool,
    /// If true, audio sending blocks to pace output.
    pub clock_audio: bool,
}

// SAFETY: The struct only contains raw pointers + booleans.
// Callers must ensure the pointed-to strings live long enough.
unsafe impl Send for NDIlib_send_create_t {}
unsafe impl Sync for NDIlib_send_create_t {}

// ---------------------------------------------------------------------------
// Source descriptor
// ---------------------------------------------------------------------------

/// Source descriptor: what the source finder lists, and what a receiver
/// connects to (#212, the NDI input "OBS manuál").
///
/// The NDI SDK declares `p_url_address` inside an anonymous union with the
/// deprecated `p_ip_address`; both are a single `*const c_char`, so a single
/// pointer field is layout-compatible with the union.
#[repr(C)]
#[derive(Debug)]
#[allow(non_camel_case_types)]
pub struct NDIlib_source_t {
    /// NDI source name (UTF-8, null-terminated), e.g. `"RESOLUME-SNV (SP-fast)"`.
    pub p_ndi_name: *const c_char,
    /// URL/IP address of the source (UTF-8, null-terminated), e.g.
    /// `"10.77.9.201:5963"`, or null. Union with the deprecated `p_ip_address`.
    pub p_url_address: *const c_char,
}

// SAFETY: raw pointers into SDK-owned, short-lived storage; the wrapper copies
// the string out immediately and never retains the struct.
unsafe impl Send for NDIlib_source_t {}
unsafe impl Sync for NDIlib_source_t {}

// ---------------------------------------------------------------------------
// Source finder (#212's source list)
// ---------------------------------------------------------------------------

/// Opaque handle returned by `NDIlib_find_create_v2`. One finder discovers
/// every NDI source on the network (and, with `show_local_sources = true`,
/// this machine's own senders).
#[allow(non_camel_case_types)]
pub enum NDIlib_find_instance_t {}

/// Passed to `NDIlib_find_create_v2` to configure a source finder.
#[repr(C)]
#[derive(Debug)]
#[allow(non_camel_case_types)]
pub struct NDIlib_find_create_t {
    /// If true, sources on THIS machine are discovered too.
    pub show_local_sources: bool,
    /// Comma-separated group list, or null for the default group.
    pub p_groups: *const c_char,
    /// Comma-separated extra IPs to search, or null.
    pub p_extra_ips: *const c_char,
}

// SAFETY: raw pointers + a bool; the caller keeps the pointed-to strings (here
// always null) alive for the duration of the `find_create` call.
unsafe impl Send for NDIlib_find_create_t {}
unsafe impl Sync for NDIlib_find_create_t {}

// ---------------------------------------------------------------------------
// Video frame
// ---------------------------------------------------------------------------

/// Video frame descriptor for `NDIlib_send_send_video_v2`.
#[repr(C)]
#[derive(Debug)]
#[allow(non_camel_case_types)]
pub struct NDIlib_video_frame_v2_t {
    /// Horizontal resolution in pixels.
    pub xres: i32,
    /// Vertical resolution in pixels.
    pub yres: i32,
    /// Pixel format.
    pub four_cc: FourCCVideoType,
    /// Frame rate numerator (e.g. 30000 for 29.97).
    pub frame_rate_n: i32,
    /// Frame rate denominator (e.g. 1001 for 29.97).
    pub frame_rate_d: i32,
    /// Picture aspect ratio (0.0 = square pixels).
    pub picture_aspect_ratio: f32,
    /// Frame format (use [`FRAME_FORMAT_PROGRESSIVE`]).
    pub frame_format_type: i32,
    /// Timecode in 100-ns intervals, or [`NDI_SEND_TIMECODE_SYNTHESIZE`].
    pub timecode: i64,
    /// Pointer to pixel data.
    pub p_data: *const u8,
    /// Number of bytes per scan line.
    pub line_stride_in_bytes: i32,
    /// Optional XML metadata string (null-terminated), or null.
    pub p_metadata: *const c_char,
    /// Timestamp in 100-ns intervals (0 = ignored).
    pub timestamp: i64,
}

unsafe impl Send for NDIlib_video_frame_v2_t {}
unsafe impl Sync for NDIlib_video_frame_v2_t {}

// ---------------------------------------------------------------------------
// Audio frame
// ---------------------------------------------------------------------------

/// Audio frame descriptor for `NDIlib_send_send_audio_v3`.
#[repr(C)]
#[derive(Debug)]
#[allow(non_camel_case_types)]
pub struct NDIlib_audio_frame_v3_t {
    /// Sample rate in Hz (e.g. 48000).
    pub sample_rate: i32,
    /// Number of audio channels.
    pub no_channels: i32,
    /// Number of samples per channel.
    pub no_samples: i32,
    /// Timecode in 100-ns intervals, or [`NDI_SEND_TIMECODE_SYNTHESIZE`].
    pub timecode: i64,
    /// Audio data format.
    pub four_cc: FourCCAudioType,
    /// Pointer to interleaved float sample data.
    pub p_data: *const f32,
    /// Stride in bytes between channels (for planar formats; 0 for interleaved).
    pub channel_stride_in_bytes: i32,
    /// Optional XML metadata string (null-terminated), or null.
    pub p_metadata: *const c_char,
    /// Timestamp in 100-ns intervals (0 = ignored).
    pub timestamp: i64,
}

unsafe impl Send for NDIlib_audio_frame_v3_t {}
unsafe impl Sync for NDIlib_audio_frame_v3_t {}
