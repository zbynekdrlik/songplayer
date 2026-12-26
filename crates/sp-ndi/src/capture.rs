//! #415: the raw receive calls (`NDIlib_recv_capture_v2`), for a program that
//! must see every frame as the sender stamped it: the post-deploy A/V gate's
//! recorder (`crates/sp-recorder`).
//!
//! `receive.rs` pulls through the SDK's FrameSync, which resamples the sound
//! and repeats or drops pictures to fit the caller's clock. That is right for
//! an item that plays and wrong for a measurement, so nothing here uses it.
//!
//! The entry points are resolved only when [`NdiCapture::connect`] is called:
//! SongPlayer itself never needs them. Signatures and enum values are from the
//! SDK's `Processing.NDI.Recv.h` and `Processing.NDI.structs.h`.

use std::ffi::{CString, c_void};
use std::ptr;
use std::sync::Arc;

use crate::error::NdiError;
use crate::receive::{
    FOURCC_UYVA, FOURCC_UYVY, NDIlib_audio_frame_v2_t, NDIlib_recv_create_v3_t,
    NDIlib_recv_instance_t, NDIlib_video_frame_v2_recv_t, RECV_BANDWIDTH_HIGHEST,
    RECV_COLOR_FORMAT_FASTEST,
};
use crate::runtime::NdiRuntime;
use crate::types::NDIlib_source_t;

/// `NDIlib_frame_type_video` / `_audio` / `_error`; every other value (none,
/// metadata, status or source change) carries nothing to record.
const FRAME_TYPE_VIDEO: i32 = 1;
const FRAME_TYPE_AUDIO: i32 = 2;
const FRAME_TYPE_ERROR: i32 = 4;

/// `NDIlib_recv_performance_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(non_camel_case_types)]
pub struct NDIlib_recv_performance_t {
    pub video_frames: i64,
    pub audio_frames: i64,
    pub metadata_frames: i64,
}

type FnRecvCaptureV2 = unsafe extern "C" fn(
    *mut NDIlib_recv_instance_t,
    *mut NDIlib_video_frame_v2_recv_t,
    *mut NDIlib_audio_frame_v2_t,
    *mut c_void,
    u32,
) -> i32;
type FnRecvFreeVideoV2 =
    unsafe extern "C" fn(*mut NDIlib_recv_instance_t, *const NDIlib_video_frame_v2_recv_t);
type FnRecvFreeAudioV2 =
    unsafe extern "C" fn(*mut NDIlib_recv_instance_t, *const NDIlib_audio_frame_v2_t);
type FnRecvGetPerformance = unsafe extern "C" fn(
    *mut NDIlib_recv_instance_t,
    *mut NDIlib_recv_performance_t,
    *mut NDIlib_recv_performance_t,
);

/// The raw capture entry points (`NdiLib::capture_fns`).
#[derive(Clone, Copy)]
pub(crate) struct CaptureFns {
    pub capture: FnRecvCaptureV2,
    pub free_video: FnRecvFreeVideoV2,
    pub free_audio: FnRecvFreeAudioV2,
    pub performance: FnRecvGetPerformance,
}

/// One received picture, valid inside [`NdiCapture::next`]'s closure.
#[derive(Debug, Clone, Copy)]
pub struct RawVideo<'a> {
    pub width: i32,
    pub height: i32,
    pub four_cc: u32,
    /// `receive::FRAME_FORMAT_TYPE_*`.
    pub format_type: i32,
    pub stride: i32,
    /// The sender's stamp, 100 ns.
    pub timecode: i64,
    /// The UYVY plane (`stride · height` bytes; a UYVA frame's alpha is left
    /// out). Empty for any other FourCC.
    pub uyvy: &'a [u8],
}

impl RawVideo<'_> {
    /// Everything but the plane: with a copy of the plane, the picture
    /// outlives the closure.
    pub fn head(&self) -> RawVideo<'static> {
        RawVideo {
            width: self.width,
            height: self.height,
            four_cc: self.four_cc,
            format_type: self.format_type,
            stride: self.stride,
            timecode: self.timecode,
            uyvy: &[],
        }
    }
}

/// One received sound block, valid inside [`NdiCapture::next`]'s closure.
#[derive(Debug)]
pub struct RawAudio<'a> {
    pub sample_rate: i32,
    /// The sender's stamp of the block's first sample, 100 ns.
    pub timecode: i64,
    /// One slice per channel, all of one length.
    pub planes: Vec<&'a [f32]>,
}

/// What one [`NdiCapture::next`] brought.
#[derive(Debug)]
pub enum Captured<'a> {
    Video(RawVideo<'a>),
    Audio(RawAudio<'a>),
    /// A frame whose own description does not hold: it was not read.
    Refused(String),
    /// Nothing to record within the wait.
    Nothing,
    /// The SDK lost the connection.
    Lost,
}

/// Bytes of a picture's UYVY plane; 0 for a FourCC without one, or a size
/// that is none.
fn uyvy_len(four_cc: u32, stride: i32, height: i32) -> usize {
    if four_cc != FOURCC_UYVY && four_cc != FOURCC_UYVA {
        return 0;
    }
    match (usize::try_from(stride), usize::try_from(height)) {
        (Ok(stride), Ok(height)) => stride * height,
        _ => 0,
    }
}

/// `(samples, stride in bytes, channels)` of a planar float block. `Err`: its
/// planes overlap or are not whole floats, or a number is negative.
fn sound_layout(
    no_samples: i32,
    channel_stride_in_bytes: i32,
    no_channels: i32,
) -> Result<(usize, usize, usize), String> {
    let refused = || {
        format!(
            "a sound block of {no_channels} channels, {no_samples} samples and \
             {channel_stride_in_bytes} bytes from one channel to the next"
        )
    };
    let number = |n: i32| usize::try_from(n).map_err(|_| refused());
    let layout @ (samples, stride, _) = (
        number(no_samples)?,
        number(channel_stride_in_bytes)?,
        number(no_channels)?,
    );
    if stride < samples * size_of::<f32>() || stride % align_of::<f32>() != 0 {
        return Err(refused());
    }
    Ok(layout)
}

/// A full-bandwidth receiver of one source, read frame by frame.
#[allow(missing_debug_implementations)]
pub struct NdiCapture {
    recv: *mut NDIlib_recv_instance_t,
    fns: CaptureFns,
    /// The span the receiver lives in (it also keeps the library loaded).
    runtime: Arc<NdiRuntime>,
}

// Every method calls the SDK: no NDI runtime on the Linux mutation runner.
// The recorder's take on the box runs them.
impl NdiCapture {
    /// Connect to `source_name` at `url` (`host:port`, as a finder lists it).
    /// With an address the SDK makes no finder of its own (`structs.h`,
    /// `NDIlib_source_t`), so this puts no query on the network.
    #[cfg_attr(test, mutants::skip)]
    pub fn connect(
        runtime: Arc<NdiRuntime>,
        source_name: &str,
        url: &str,
        recv_name: &str,
    ) -> Result<Self, NdiError> {
        let recv_fns = runtime
            .recv
            .ok_or(NdiError::ReceiveFailed("the receive symbols are missing"))?;
        let fns = runtime.capture_fns()?;
        let c_string = |s: &str| {
            CString::new(s).map_err(|_| NdiError::ReceiveFailed("a name with a NUL byte"))
        };
        let (name, url, recv_name) = (c_string(source_name)?, c_string(url)?, c_string(recv_name)?);
        let create = NDIlib_recv_create_v3_t {
            source_to_connect_to: NDIlib_source_t {
                p_ndi_name: name.as_ptr(),
                p_url_address: url.as_ptr(),
            },
            color_format: RECV_COLOR_FORMAT_FASTEST,
            bandwidth: RECV_BANDWIDTH_HIGHEST,
            allow_video_fields: false,
            p_ndi_recv_name: recv_name.as_ptr(),
        };
        // SAFETY: `create` and its strings outlive the call; the SDK copies them.
        let recv = unsafe { (recv_fns.recv_create_v3)(&create) };
        if recv.is_null() {
            return Err(NdiError::ReceiveFailed("recv_create_v3 returned null"));
        }
        Ok(Self { recv, fns, runtime })
    }

    /// Whether the receiver is connected to its source.
    #[cfg_attr(test, mutants::skip)]
    pub fn connected(&self) -> bool {
        // SAFETY: `recv` is live until the drop.
        self.runtime
            .recv
            .is_some_and(|fns| unsafe { (fns.recv_get_no_connections)(self.recv) } > 0)
    }

    /// Frames the SDK received, and frames it dropped because this program
    /// did not take them in time.
    #[cfg_attr(test, mutants::skip)]
    pub fn performance(&self) -> (NDIlib_recv_performance_t, NDIlib_recv_performance_t) {
        let mut total = NDIlib_recv_performance_t::default();
        let mut dropped = NDIlib_recv_performance_t::default();
        // SAFETY: `recv` is live; both structs are the SDK's layout.
        unsafe { (self.fns.performance)(self.recv, &mut total, &mut dropped) };
        (total, dropped)
    }

    /// Wait up to `timeout_ms` for the next frame and hand it to `take`. Its
    /// buffer goes back to the SDK when `take` returns.
    #[cfg_attr(test, mutants::skip)]
    pub fn next<R>(&mut self, timeout_ms: u32, take: impl FnOnce(Captured<'_>) -> R) -> R {
        let mut video = NDIlib_video_frame_v2_recv_t::empty();
        let mut audio = NDIlib_audio_frame_v2_t::empty();
        // SAFETY: `recv` is live; both structs are the SDK's layout; a null
        // metadata pointer means none is wanted.
        let kind = unsafe {
            (self.fns.capture)(
                self.recv,
                &mut video,
                &mut audio,
                ptr::null_mut(),
                timeout_ms,
            )
        };
        match kind {
            FRAME_TYPE_VIDEO => {
                let len = uyvy_len(video.four_cc, video.line_stride_in_bytes, video.yres);
                let uyvy = if len == 0 || video.p_data.is_null() {
                    &[][..]
                } else {
                    // SAFETY: a UYVY / UYVA frame starts with `yres` rows of
                    // `stride` bytes, valid until it is freed below.
                    unsafe { std::slice::from_raw_parts(video.p_data, len) }
                };
                let out = take(Captured::Video(RawVideo {
                    width: video.xres,
                    height: video.yres,
                    four_cc: video.four_cc,
                    format_type: video.frame_format_type,
                    stride: video.line_stride_in_bytes,
                    timecode: video.timecode,
                    uyvy,
                }));
                // SAFETY: the frame this capture returned, freed once.
                unsafe { (self.fns.free_video)(self.recv, &video) };
                out
            }
            FRAME_TYPE_AUDIO => {
                let layout = sound_layout(
                    audio.no_samples,
                    audio.channel_stride_in_bytes,
                    audio.no_channels,
                );
                let out = take(match layout {
                    Err(refused) => Captured::Refused(refused),
                    Ok(_) if audio.p_data.is_null() => {
                        Captured::Refused("a sound block without data".into())
                    }
                    Ok((samples, stride, channels)) => Captured::Audio(RawAudio {
                        sample_rate: audio.sample_rate,
                        timecode: audio.timecode,
                        planes: (0..channels)
                            // SAFETY: planar float, one plane of `samples`
                            // per channel, `stride` bytes apart and at least
                            // that long (`sound_layout`), valid until the
                            // frame is freed below.
                            .map(|c| unsafe {
                                let plane = audio.p_data.cast::<u8>().add(c * stride).cast::<f32>();
                                std::slice::from_raw_parts(plane, samples)
                            })
                            .collect(),
                    }),
                });
                // SAFETY: the frame this capture returned, freed once.
                unsafe { (self.fns.free_audio)(self.recv, &audio) };
                out
            }
            FRAME_TYPE_ERROR => take(Captured::Lost),
            _ => take(Captured::Nothing),
        }
    }
}

impl Drop for NdiCapture {
    #[cfg_attr(test, mutants::skip)] // needs a loaded NDI runtime
    fn drop(&mut self) {
        if let Some(fns) = self.runtime.recv {
            // SAFETY: created by `connect`, destroyed once; no frame of it is
            // out (`next` frees each before it returns).
            unsafe { (fns.recv_destroy)(self.recv) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::receive::FOURCC_UYVA;

    #[test]
    fn only_a_uyvy_plane_is_read() {
        assert_eq!(uyvy_len(FOURCC_UYVY, 3840, 1080), 3840 * 1080);
        // UYVA: its first plane only.
        assert_eq!(uyvy_len(FOURCC_UYVA, 3904, 4), 15_616);
        assert_eq!(uyvy_len(0x3231_564E, 1920, 1080), 0, "NV12");
        assert_eq!(uyvy_len(FOURCC_UYVY, -3840, 1080), 0);
        assert_eq!(uyvy_len(FOURCC_UYVY, 3840, -1), 0);
    }

    #[test]
    fn a_sound_block_whose_planes_overlap_is_refused() {
        assert_eq!(sound_layout(1600, 6400, 2), Ok((1600, 6400, 2)));
        assert_eq!(sound_layout(1600, 6464, 2), Ok((1600, 6464, 2)), "padded");
        assert_eq!(
            sound_layout(1600, 6396, 2).unwrap_err(),
            "a sound block of 2 channels, 1600 samples and 6396 bytes from one channel to the next"
        );
        assert!(sound_layout(1600, 6402, 2).is_err(), "no whole float");
        assert!(sound_layout(1600, 0, 2).is_err());
        assert!(sound_layout(-1, 6400, 2).is_err());
        assert!(sound_layout(1600, -6400, 2).is_err());
        assert!(sound_layout(1600, 6400, -1).is_err());
    }

    #[test]
    fn a_picture_s_head_is_all_but_its_plane() {
        let raw = RawVideo {
            width: 1,
            height: 2,
            four_cc: 3,
            format_type: 4,
            stride: 5,
            timecode: 6,
            uyvy: &[7; 10],
        };
        let head = raw.head();
        assert_eq!(
            (head.width, head.height, head.four_cc, head.format_type),
            (1, 2, 3, 4)
        );
        assert_eq!((head.stride, head.timecode, head.uyvy.len()), (5, 6, 0));
    }

    #[test]
    fn the_performance_struct_is_three_64_bit_counts() {
        assert_eq!(std::mem::size_of::<NDIlib_recv_performance_t>(), 24);
        assert_eq!(
            std::mem::offset_of!(NDIlib_recv_performance_t, audio_frames),
            8
        );
    }
}
