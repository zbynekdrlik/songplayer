//! Media Foundation video-only reader.
//!
//! #223 S3b: a reader opens its file in a [`DecodeMode`]
//! ([`MediaFoundationVideoReader::open_with`]). `Software` (the default, and
//! [`MediaFoundationVideoReader::open`]) is the path every song took before:
//! Media Foundation's software decoders, each picture locked out of a
//! system-memory buffer. `Hardware` gives the source reader a Direct3D 11
//! device on the GPU (`hw_session.rs`: `sp_gpu::VideoDevice` behind a DXGI
//! device manager, `MF_SOURCE_READER_D3D_MANAGER`), so the decoder MFT
//! decodes with DXVA and hands each picture over as a DXGI surface, which is
//! copied back in the software path's NV12 layout (`dxgi_frame.rs`). The path
//! really used is read from every picture ([`DecodePath::of_picture`]), and
//! the hardware path never kills a song: a failed open, or a decode error on
//! the D3D path, falls back to software for that file with a WARN. Every
//! decision is `crate::hw_decode`'s (Linux-tested); this file only calls
//! Media Foundation.
//!
//! #282: a reader opened with a decode cap (`open_with`'s `max_height`)
//! opens a file whose picture is larger than the cap's 16:9 box SCALED: a
//! second source reader with
//! `MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING` and the NV12 output
//! type's `MF_MT_FRAME_SIZE` at `hw_decode::scaled_size`, so Media
//! Foundation's video processor scales each picture at decode (on the GPU
//! on the D3D path). The first reader is made exactly as before and only
//! read for the stream's own size; a file inside the box keeps it, with no
//! other call. What the scaled output type carries, and the native facts
//! it keeps, is `mf_scaled.rs`; the reader's scaled half (the second
//! reader, its log lines, the first picture's re-read of the decoder's
//! output) is the child module `mf_reader_scaled.rs`. A scaled open Media
//! Foundation refuses, negotiates at another size (`hw_decode::scale_took`),
//! or where the decoder's padding could reach the processor
//! (`hw_decode::scaled_open_safe`, the green strip: judged at open; on the
//! D3D path only a stream of whole 16-pixel blocks, or one whose decoder
//! already shows the native aperture, is scaled) opens unscaled, with a
//! WARN: never a dead song. A scaled picture lies in the video processor's
//! texture, so it tells nothing of the decoder's own path
//! (`hw_decode::decoder_path_visible`).
//!
//! #279 P3a: a `GpuResident` reader's session is its pipeline's producer
//! device (`hw_session.rs`), and each picture in a DXGI surface is copied
//! into the producer's ring instead of read back (the child module
//! `mf_reader_resident.rs`, `dxgi_frame.rs::DxgiSurface::picture`): the
//! frame carries `gpu` and no bytes. Once the producer is retired its
//! pictures are read back as a `Hardware` reader's, on the same decoder. A
//! copy that fails is a decode error, so the reader goes on in software
//! exactly as after any decode error on the D3D path, and lets go of its
//! session: the session's reference to the producer goes, the reader's
//! `mode` keeps one to the song's end. The producer stays in its
//! pipeline's lease, which decides its life (`gpu_resident::Lease`: a dead
//! ring is dropped at the next GPU-resident open with the 30 s backoff).

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tracing::{debug, info, warn};

use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaBuffer, IMFMediaType, IMFSample, IMFSourceReader, IMFTransform,
    MF_API_VERSION, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE, MF_PD_DURATION,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SOURCE_READER_D3D_MANAGER,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READER_MEDIASOURCE, MF_SOURCE_READERF_ENDOFSTREAM, MFCreateAttributes,
    MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Video, MFSTARTUP_NOSOCKET,
    MFStartup, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::core::PCWSTR;

use super::dxgi_frame::DxgiSurface;
use super::hw_session::{HwDevice, HwSession};
use super::mf_scaled::{
    ScaledOpenFacts, ScaledType, area_of, frame_rate_of, known_frame_size, native_media_type,
};
use crate::error::DecoderError;
use crate::hw_decode::{
    DecodeMode, DecodePath, FallbackGate, FallbackStage, HwFallback, OnDecodeError, PathNote,
    PathTracker, Resume, decoder_path_visible, hw_counters, scale_took, scaled_frame_rate,
    scaled_size, visible_reference, visible_size,
};
use crate::nv12_visible::visible_copy;
use crate::stream::{MediaStream, VideoStream};
use crate::types::{DecodedVideoFrame, PixelFormat};

// #282: the reader's scaled half (the second source reader, its log lines,
// the first picture's re-read, the tests' accessors), split for the cap.
#[path = "mf_reader_scaled.rs"]
mod scaled;
// #279 P3a: a DXGI surface's picture copied into the ring or read back.
#[path = "mf_reader_resident.rs"]
mod resident;

pub(super) const VIDEO_STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// Video-only Media Foundation source reader.
pub struct MediaFoundationVideoReader {
    reader: IMFSourceReader,
    /// The file, for a software reopen (#223 S3b).
    path: PathBuf,
    duration_ms: u64,
    width: u32,
    height: u32,
    frame_rate_num: u32,
    frame_rate_den: u32,
    /// The negotiated type carried `MF_MT_FRAME_RATE`; `false` = the
    /// 29.97 fps fallback.
    frame_rate_known: bool,
    /// The size a D3D11 picture is cut to (`hw_decode::visible_size`),
    /// never the padded surface: the stream's own size (the native type's
    /// `MF_MT_FRAME_SIZE`), or the requested size of a scaled open (#282,
    /// `hw_decode::visible_reference`).
    reference: Option<(u32, u32)>,
    /// #282: the stream's own size when the file was opened scaled to the
    /// decode cap.
    scaled_from: Option<(u32, u32)>,
    /// #282: what the scaled open read of Media Foundation: the transform
    /// chain, what the decoder hands the video processor at the open and at
    /// the first picture, the native aperture and the colour descriptions
    /// (`None` unscaled).
    scaled_facts: Option<ScaledOpenFacts>,
    /// #282: the decoder MFT of a scaled open, kept until the first
    /// picture's re-read of its output type, then let go.
    decoder_mft: Option<IMFTransform>,
    /// #282: the decode cap the reader was opened with. A software reopen
    /// after a decode error on the D3D path keeps it but judges the scale
    /// afresh (`hw_decode::scaled_open_safe` reads the new decoder), so the
    /// picture size can change mid-song, either way: a D3D11 open that
    /// scaled, then a reopen that is refused, goes on at the stream's own
    /// size; a D3D11 open that was refused (not whole 16-pixel blocks, no
    /// native aperture shown), then a software reopen that scales, goes on
    /// at the scaled size. The canvas fits any size.
    max_height: Option<u32>,
    /// What the caller asked for.
    mode: DecodeMode,
    /// The device manager while the source reader runs on the D3D path;
    /// `None` in software and after a fall back.
    hw: Option<HwSession>,
    /// The adapter the D3D path opened on (kept after a fall back).
    adapter: Option<String>,
    /// The path of the pictures handed over.
    paths: PathTracker,
    /// Why this file left the hardware path, if it did.
    fallback: Option<HwFallback>,
    /// Whether a decode error may still reopen the file in software (once).
    gate: FallbackGate,
    resume: Resume,
    /// A test's injected decode failure for the next read.
    inject_failure: bool,
}

// SAFETY: IMFSourceReader (and the decoder IMFTransform a scaled open keeps
// until its first picture, #282) are COM interfaces that windows-rs marks as
// !Send. MFCreateSourceReaderFromURL initialises MF in STA mode
// (COINIT_APARTMENTTHREADED). Once opened the reader is driven from a single
// worker thread in the playback pipeline; ownership transfer across threads
// happens only when the owning thread is done with the reader, its decoder
// MFT included.  We therefore assert Send manually, matching the same pattern
// used by all video/audio readers in this crate.
unsafe impl Send for MediaFoundationVideoReader {}

/// What a source reader negotiated at open.
struct Opened {
    reader: IMFSourceReader,
    duration_ms: u64,
    width: u32,
    height: u32,
    frame_rate_num: u32,
    frame_rate_den: u32,
    frame_rate_known: bool,
    reference: Option<(u32, u32)>,
    scaled_from: Option<(u32, u32)>,
    scaled_facts: Option<ScaledOpenFacts>,
    decoder_mft: Option<IMFTransform>,
}

impl MediaFoundationVideoReader {
    /// Open `path` in software with no decode cap
    /// (`open_with(path, DecodeMode::Software, None)`).
    #[cfg_attr(test, mutants::skip)]
    pub fn open(path: &Path) -> Result<Self, DecoderError> {
        Self::open_with(path, DecodeMode::Software, None)
    }

    /// Open `path` in `mode` (#223 S3b). A `Hardware` open that cannot set up
    /// the D3D path opens the file in software (WARN, [`Self::hw_fallback`]);
    /// only a file that does not open in software either is an error.
    ///
    /// #282: under a decode cap (`max_height`, rows) a picture larger than
    /// the cap's 16:9 box is decoded scaled into it
    /// (`hw_decode::scaled_size`); `None` decodes every file at its own size
    /// (what a reader that measures the FILE needs: the video upgrade's
    /// facts, the repair's codec).
    #[cfg_attr(test, mutants::skip)]
    pub fn open_with(
        path: &Path,
        mode: DecodeMode,
        max_height: Option<u32>,
    ) -> Result<Self, DecoderError> {
        com_startup()?;
        let device = match &mode {
            DecodeMode::Software => None,
            DecodeMode::Hardware => Some(HwDevice::Picked),
            DecodeMode::GpuResident(producer) => Some(HwDevice::Producer(Arc::clone(producer))),
        };
        match device {
            None => {
                let opened = Self::create(path, None, max_height)?;
                Ok(Self::from_opened(path, mode, opened, None, max_height))
            }
            Some(device) => Self::open_hardware(path, mode, device, max_height),
        }
    }

    /// `Hardware` mode on a WARP device instead of the picked GPU: the
    /// Windows CI test of a refused video device. `windows-latest`'s WARP
    /// refuses the video device (`sp_gpu::VideoDevice::new_warp` is
    /// DXGI_ERROR_UNSUPPORTED), so this open falls back to software at open
    /// with that reason; it never reaches the D3D path.
    #[doc(hidden)]
    #[cfg_attr(test, mutants::skip)]
    pub fn open_hardware_on_warp(path: &Path) -> Result<Self, DecoderError> {
        com_startup()?;
        Self::open_hardware(path, DecodeMode::Hardware, HwDevice::Warp, None)
    }

    /// Open `path` on the D3D path in `mode` (`Hardware` or, #279 P3a,
    /// `GpuResident`) on `device`, else in software (`FallbackStage::Open`).
    fn open_hardware(
        path: &Path,
        mode: DecodeMode,
        device: HwDevice,
        max_height: Option<u32>,
    ) -> Result<Self, DecoderError> {
        hw_counters().requested();
        let attempt = HwSession::new(device).and_then(|session| {
            let opened = Self::create(path, Some(&session), max_height)
                .map_err(|e| format!("the source reader refused the D3D11 device: {e}"))?;
            Ok((opened, session))
        });
        match attempt {
            Ok((opened, session)) => {
                info!(
                    file = %path.display(),
                    adapter = session.adapter_name(),
                    mode = mode.as_str(),
                    width = opened.width,
                    height = opened.height,
                    "mf_reader: opened on the D3D11 path (hardware decode requested)"
                );
                if session.producer().is_some() {
                    hw_counters().resident_open();
                }
                let adapter = session.adapter_name().to_string();
                let mut reader = Self::from_opened(path, mode, opened, Some(session), max_height);
                reader.adapter = Some(adapter);
                reader.gate.arm();
                Ok(reader)
            }
            Err(reason) => {
                let fallback = HwFallback {
                    stage: FallbackStage::Open,
                    reason,
                };
                warn!(
                    file = %path.display(),
                    fallback = %fallback.describe(),
                    "mf_reader: hardware decode did not open; this file decodes in software"
                );
                let opened = Self::create(path, None, max_height)?;
                hw_counters().fell_back(&fallback);
                let mut reader = Self::from_opened(path, mode, opened, None, max_height);
                reader.fallback = Some(fallback);
                Ok(reader)
            }
        }
    }

    fn from_opened(
        path: &Path,
        mode: DecodeMode,
        opened: Opened,
        hw: Option<HwSession>,
        max_height: Option<u32>,
    ) -> Self {
        Self {
            reader: opened.reader,
            path: path.to_path_buf(),
            duration_ms: opened.duration_ms,
            width: opened.width,
            height: opened.height,
            frame_rate_num: opened.frame_rate_num,
            frame_rate_den: opened.frame_rate_den,
            frame_rate_known: opened.frame_rate_known,
            reference: opened.reference,
            scaled_from: opened.scaled_from,
            scaled_facts: opened.scaled_facts,
            decoder_mft: opened.decoder_mft,
            max_height,
            mode,
            hw,
            adapter: None,
            paths: PathTracker::default(),
            fallback: None,
            gate: FallbackGate::default(),
            resume: Resume::default(),
            inject_failure: false,
        }
    }

    /// A source reader on `path` with NV12 output, on `hw`'s device when
    /// given (the D3D path), else in software (no device: the reader before
    /// #223 S3b, unchanged). #282: a picture larger than `max_height`'s box
    /// is opened scaled ([`Self::open_scaled`]); a refused scaled open, and
    /// every file inside the box, take the reader made first, configured
    /// exactly as before.
    fn create(
        path: &Path,
        hw: Option<&HwSession>,
        max_height: Option<u32>,
    ) -> Result<Opened, DecoderError> {
        let wide_path: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let reader = Self::source_reader(&wide_path, hw, false)?;
        // The native type is read before any output type is set: the
        // source reader loads no decoder until `SetCurrentMediaType`.
        let native_type = native_media_type(&reader);
        let native = native_type.as_ref().and_then(known_frame_size);
        let scale = native
            .zip(max_height)
            .and_then(|(size, cap)| scaled_size(size, cap).map(|to| (size, to)));
        if let Some((from, to)) = scale {
            let on = if hw.is_some() { "D3D11" } else { "software" };
            let shape = ScaledType::new(native_type.as_ref(), from, to);
            match Self::open_scaled(path, &wide_path, hw, &shape) {
                Ok(opened) => {
                    hw_counters().scaled_open();
                    return Ok(opened);
                }
                Err(e) => {
                    hw_counters().scale_refused();
                    warn!(
                        file = %path.display(),
                        from = %format!("{}x{}", from.0, from.1),
                        to = %format!("{}x{}", to.0, to.1),
                        path = on,
                        error = %e,
                        "mf_reader: the scaled open was refused; this file decodes at its own size"
                    );
                }
            }
        }
        Self::configure(reader, hw, native, None)
    }

    /// A source reader on the NUL-terminated `wide_path`, with hardware
    /// transforms, `hw`'s device manager when given, and (#282, `advanced`)
    /// Media Foundation's video processor
    /// (`MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING`;
    /// `MF_READWRITE_DISABLE_CONVERTERS` stays unset, as it requires).
    fn source_reader(
        wide_path: &[u16],
        hw: Option<&HwSession>,
        advanced: bool,
    ) -> Result<IMFSourceReader, DecoderError> {
        let mut attrs: Option<IMFAttributes> = None;
        unsafe {
            MFCreateAttributes(&mut attrs, 3)
                .map_err(|e| DecoderError::ComInit(format!("MFCreateAttributes: {e}")))?;
        }
        let attrs = attrs
            .ok_or_else(|| DecoderError::ComInit("MFCreateAttributes returned null".into()))?;
        unsafe {
            attrs
                .SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)
                .map_err(|e| {
                    DecoderError::ComInit(format!("SetUINT32 ENABLE_HARDWARE_TRANSFORMS: {e}"))
                })?;
        }
        if let Some(hw) = hw {
            unsafe { attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, hw.manager()) }.map_err(
                |e| DecoderError::ComInit(format!("SetUnknown SOURCE_READER_D3D_MANAGER: {e}")),
            )?;
        }
        if advanced {
            unsafe { attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1) }
                .map_err(|e| {
                    DecoderError::ComInit(format!(
                        "SetUINT32 ENABLE_ADVANCED_VIDEO_PROCESSING: {e}"
                    ))
                })?;
        }
        unsafe {
            MFCreateSourceReaderFromURL(PCWSTR(wide_path.as_ptr()), Some(&attrs))
                .map_err(|e| DecoderError::SourceReader(e.to_string()))
        }
    }

    /// Negotiate NV12 output on `reader` (at `scaled`'s type when given,
    /// #282) and read what it negotiated. A scaled type Media Foundation
    /// negotiated at another size is refused (`hw_decode::scale_took`).
    fn configure(
        reader: IMFSourceReader,
        hw: Option<&HwSession>,
        native: Option<(u32, u32)>,
        scaled: Option<&ScaledType>,
    ) -> Result<Opened, DecoderError> {
        let requested = scaled.map(|shape| shape.size);
        // Negotiate NV12 output.
        let video_type = Self::make_video_output_type(scaled)?;
        unsafe {
            reader
                .SetCurrentMediaType(VIDEO_STREAM, None, &video_type)
                .map_err(|e| {
                    DecoderError::NoStream(format!("video: SetCurrentMediaType failed: {e}"))
                })?;
        }

        let negotiated_video: IMFMediaType = unsafe {
            reader
                .GetCurrentMediaType(VIDEO_STREAM)
                .map_err(|e| DecoderError::ReadSample(format!("GetCurrentMediaType video: {e}")))?
        };
        let decoded = frame_size(&negotiated_video);
        if let Some(requested) = requested
            && !scale_took(requested, decoded)
        {
            return Err(DecoderError::NoStream(format!(
                "video: the scaled type was negotiated at {}x{}, not {}x{}",
                decoded.0, decoded.1, requested.0, requested.1
            )));
        }
        let reference = visible_reference(native, requested);
        let (width, height) = match hw {
            Some(_) => visible_size(decoded, reference),
            None => decoded,
        };
        let rate = scaled_frame_rate(
            frame_rate_of(&negotiated_video),
            scaled.and_then(|shape| shape.native_rate),
            requested.is_some(),
        );
        let (frame_rate_num, frame_rate_den, frame_rate_known) = match rate {
            Some(packed) => ((packed >> 32) as u32, packed as u32, true),
            None => {
                tracing::warn!(
                    "MF_MT_FRAME_RATE unavailable; falling back to 30000/1001 (29.97 fps)"
                );
                (30000, 1001, false)
            }
        };

        let duration_ms: u64 = unsafe {
            match reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            {
                Ok(pv) => u64::try_from(&pv).unwrap_or(0) / 10_000,
                Err(_) => 0,
            }
        };

        Ok(Opened {
            reader,
            duration_ms,
            width,
            height,
            frame_rate_num,
            frame_rate_den,
            frame_rate_known,
            reference,
            scaled_from: requested.and(native),
            scaled_facts: None,
            decoder_mft: None,
        })
    }

    /// The codec the file's video stream is compressed with, as the native
    /// media type's subtype text (`AV01`, `VP90`, `H264`, `HEVC`;
    /// [`crate::subtype::subtype_name`]). `None` when MF does not answer.
    /// The decode bench reports it (#223 S0), so a measured sample is known to
    /// be the codec it is named after.
    #[cfg_attr(test, mutants::skip)]
    pub fn codec(&self) -> Option<String> {
        let native: IMFMediaType =
            unsafe { self.reader.GetNativeMediaType(VIDEO_STREAM, 0) }.ok()?;
        let guid = unsafe { native.GetGUID(&MF_MT_SUBTYPE) }.ok()?;
        Some(crate::subtype::subtype_name(
            guid.data1, guid.data2, guid.data3, guid.data4,
        ))
    }

    /// Whether [`VideoStream::frame_rate`] is the stream's own rate, not the
    /// 29.97 fps fallback `open` takes when MF reports none. The decode bench
    /// (#223 S0) judges D2's budget only against a known rate.
    pub fn frame_rate_known(&self) -> bool {
        self.frame_rate_known
    }

    /// What the caller asked for (#223 S3b).
    pub fn decode_mode(&self) -> DecodeMode {
        self.mode.clone()
    }

    /// The path the last picture handed over really came out of (#223 S3b):
    /// `Hardware` = a DXGI surface from the GPU decoder. `None` before the
    /// first picture.
    pub fn decode_path(&self) -> Option<DecodePath> {
        self.paths.last()
    }

    /// How often a picture's path differed from the one before it
    /// (`PathTracker::changes`): 0 = every picture handed over so far came
    /// out of one path.
    pub fn path_changes(&self) -> u32 {
        self.paths.changes()
    }

    /// The adapter the D3D path opened on, if it did.
    pub fn hw_adapter(&self) -> Option<&str> {
        self.adapter.as_deref()
    }

    /// Why this file left the hardware path, if it did.
    pub fn hw_fallback(&self) -> Option<&HwFallback> {
        self.fallback.as_ref()
    }

    /// Make the next read fail as a decode error on the D3D path would, so
    /// the reader reopens the file in software once, even when it opened in
    /// software: the only way CI (no GPU) runs the mid-stream fall back.
    /// For tests, not production.
    #[doc(hidden)]
    pub fn fail_next_read_for_test(&mut self) {
        self.inject_failure = true;
        self.gate.arm();
    }

    /// The NV12 output type; `scaled`'s when given (#282: the video
    /// processor scales to it, `ScaledType::apply`), else at the stream's
    /// own size.
    fn make_video_output_type(scaled: Option<&ScaledType>) -> Result<IMFMediaType, DecoderError> {
        let media_type: IMFMediaType =
            unsafe { MFCreateMediaType().map_err(|e| DecoderError::NoStream(e.to_string()))? };
        unsafe {
            media_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| DecoderError::NoStream(e.to_string()))?;
            media_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                .map_err(|e| DecoderError::NoStream(e.to_string()))?;
        }
        if let Some(shape) = scaled {
            shape.apply(&media_type)?;
        }
        Ok(media_type)
    }

    /// A software decoder's picture (#388 review item 3: its VISIBLE
    /// picture, `nv12_visible::visible_copy` of the current type's size,
    /// its display aperture and the `reference` size: a decoder's padding
    /// is never handed over as picture) as NV12 bytes in a recycled buffer,
    /// with its width, height and stride.
    fn lock_video_buffer(
        buffer: &IMFMediaBuffer,
        reader: &IMFSourceReader,
        reference: Option<(u32, u32)>,
    ) -> Result<(Vec<u8>, u32, u32, u32), DecoderError> {
        let media_type: IMFMediaType = unsafe {
            reader
                .GetCurrentMediaType(VIDEO_STREAM)
                .map_err(|e| DecoderError::ReadSample(e.to_string()))?
        };
        let decoded = frame_size(&media_type);
        let stride = unsafe {
            media_type
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|s| s as u32)
                .unwrap_or(decoded.0)
        };
        let aperture = area_of(&media_type, &MF_MT_MINIMUM_DISPLAY_APERTURE);

        let mut data_ptr: *mut u8 = std::ptr::null_mut();
        let mut max_len: u32 = 0;
        let mut current_len: u32 = 0;

        unsafe {
            buffer
                .Lock(&mut data_ptr, Some(&mut max_len), Some(&mut current_len))
                .map_err(|e| DecoderError::BufferLock(e.to_string()))?;
        }

        let len = current_len as usize;
        let visible = visible_copy(decoded, aperture, reference, stride, len);
        let nv12: Vec<u8> = if current_len == 0 {
            Vec::new()
        } else {
            // Fill a RECYCLED buffer (capacity >= len, cleared) via
            // `extend_from_slice` into retained capacity — no demand-zero page
            // fault after the first frame of a resolution (#203 2b). The
            // paced path wraps this Vec in `to_paced_frame` (the only path
            // since #221 lane 3), so its last-owner drop returns the
            // allocation to `frame_pool` for reuse.
            // #207: FALLIBLE — a host OOM (out of commit) returns a typed
            // `FrameAlloc` error the pipeline maps to a dropped frame instead of
            // aborting the whole process (`handle_alloc_error`, the #156 class).
            match crate::frame_pool::try_take(visible.map_or(len, |copy| copy.bytes())) {
                Ok(mut buf) => {
                    // SAFETY: `data_ptr .. data_ptr + len` is the MF-locked
                    // buffer, valid until `Unlock` below; `extend_from_slice`
                    // copies out of it. `visible_copy` keeps both of its
                    // ranges inside `len`.
                    let src = unsafe { std::slice::from_raw_parts(data_ptr, len) };
                    match visible {
                        Some(copy) => {
                            buf.extend_from_slice(&src[..copy.luma]);
                            let chroma = copy.chroma_at..copy.chroma_at + copy.chroma_len;
                            buf.extend_from_slice(&src[chroma]);
                        }
                        None => buf.extend_from_slice(src),
                    }
                    buf
                }
                Err(e) => {
                    // Unlock before propagating so the MF buffer is never left
                    // locked on the drop path.
                    unsafe {
                        let _ = buffer.Unlock();
                    }
                    return Err(DecoderError::FrameAlloc(e.bytes));
                }
            }
        };

        unsafe {
            buffer
                .Unlock()
                .map_err(|e| DecoderError::BufferLock(e.to_string()))?;
        }

        let (width, height) = visible.map_or(decoded, |copy| (copy.width, copy.height));
        Ok((nv12, width, height, stride))
    }

    /// The next sample and its timestamp (100 ns), `None` at the end.
    fn read_sample(&mut self) -> Result<Option<(IMFSample, i64)>, DecoderError> {
        // When hardware transforms are enabled, `ReadSample` is permitted to
        // return `S_OK` with a null sample while the decoder is still
        // draining pre-roll frames — the caller must keep calling until a
        // sample comes out or the end-of-stream flag is set. Cap the retry
        // count so a broken source can't spin forever.
        const MAX_NULL_RETRIES: usize = 64;

        let mut null_retries = 0_usize;
        loop {
            let mut flags: u32 = 0;
            let mut timestamp_100ns: i64 = 0;
            let mut actual_stream_index: u32 = 0;
            let mut sample: Option<IMFSample> = None;

            unsafe {
                self.reader
                    .ReadSample(
                        VIDEO_STREAM,
                        0,
                        Some(&mut actual_stream_index as *mut _),
                        Some(&mut flags as *mut _),
                        Some(&mut timestamp_100ns as *mut _),
                        Some(&mut sample as *mut _),
                    )
                    .map_err(|e| DecoderError::ReadSample(e.to_string()))?;
            }

            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }

            if let Some(s) = sample {
                return Ok(Some((s, timestamp_100ns)));
            }

            null_retries += 1;
            if null_retries >= MAX_NULL_RETRIES {
                return Err(DecoderError::ReadSample(format!(
                    "ReadSample returned null without EOS {MAX_NULL_RETRIES} times"
                )));
            }
        }
    }

    /// The next decoded picture the caller does not have yet, from a DXGI
    /// surface on the D3D path (read back, or #279 P3a copied into the
    /// producer's ring: `gpu`) or from a system-memory buffer (software).
    /// After a software reopen, the pictures `Resume` drops are dropped
    /// before any readback (each still costs its decode).
    fn read_picture(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        let (sample, timestamp_ms) = loop {
            let Some((sample, timestamp_100ns)) = self.read_sample()? else {
                return Ok(None);
            };
            let timestamp_ms = (timestamp_100ns.max(0) / 10_000) as u64;
            if !self.resume.skips(timestamp_ms) {
                break (sample, timestamp_ms);
            }
        };
        let surface = if self.hw.is_some() {
            DxgiSurface::of(&sample)?
        } else {
            None
        };
        let (data, width, height, stride, path, gpu) = match surface {
            Some(surface) => self.surface_picture(&surface)?,
            None => {
                let buffer: IMFMediaBuffer = unsafe {
                    sample
                        .ConvertToContiguousBuffer()
                        .map_err(|e| DecoderError::BufferLock(e.to_string()))?
                };
                let (data, width, height, stride) =
                    Self::lock_video_buffer(&buffer, &self.reader, self.reference)?;
                (
                    data,
                    width,
                    height,
                    stride,
                    DecodePath::of_picture(None),
                    None,
                )
            }
        };
        self.observe(path);
        self.reread_decoder_output();

        if timestamp_ms > self.duration_ms {
            self.duration_ms = timestamp_ms;
        }

        Ok(Some(DecodedVideoFrame {
            data,
            width,
            height,
            stride,
            timestamp_ms,
            pixel_format: PixelFormat::Nv12,
            gpu,
        }))
    }

    /// Record the path of a picture (`PathTracker`): the first one on the
    /// D3D path, and any later change of path on it, is counted and logged,
    /// so a silent software decode is seen.
    fn observe(&mut self, path: DecodePath) {
        let visible = decoder_path_visible(self.hw.is_some(), self.scaled_from.is_some());
        let note = self.paths.observe(path, visible);
        let file = self.path.display();
        let adapter = self.adapter.as_deref().unwrap_or("?");
        match (note, path) {
            (PathNote::Nothing, _) => {}
            (PathNote::First, DecodePath::Hardware) => {
                hw_counters().first_picture(path);
                info!(
                    file = %file,
                    adapter,
                    "mf_reader: hardware decode active (decoder surfaces, D3D11_BIND_DECODER)"
                );
            }
            (PathNote::First, DecodePath::Software) => {
                hw_counters().first_picture(path);
                warn!(
                    file = %file,
                    adapter,
                    "mf_reader: the D3D11 path is set up, but Media Foundation decodes this file in software"
                );
            }
            (PathNote::Changed { from }, _) => {
                hw_counters().path_changed();
                warn!(
                    file = %file,
                    adapter,
                    from = from.as_str(),
                    to = path.as_str(),
                    "mf_reader: the decode path changed mid-file with no error"
                );
            }
        }
    }

    /// Reopen the file in software after `error` on the D3D path, where the
    /// last picture handed over was (#223 S3b, once per file). #282: under
    /// the reader's decode cap, the scale judged afresh, so the rest of the
    /// song may come at another size than before (`max_height`'s doc).
    fn reopen_in_software(&mut self, error: &DecoderError) -> Result<(), DecoderError> {
        let fallback = HwFallback {
            stage: FallbackStage::MidStream,
            reason: error.to_string(),
        };
        warn!(
            file = %self.path.display(),
            fallback = %fallback.describe(),
            "mf_reader: a decode error on the D3D11 path; this file goes on in software"
        );
        // The D3D11 open's decoder MFT is let go before its session is.
        self.decoder_mft = None;
        let opened = Self::create(&self.path, None, self.max_height)?;
        hw_counters().fell_back(&fallback);
        self.fallback = Some(fallback);
        self.reader = opened.reader;
        self.hw = None;
        self.width = opened.width;
        self.height = opened.height;
        self.reference = opened.reference;
        self.scaled_from = opened.scaled_from;
        self.scaled_facts = opened.scaled_facts;
        self.decoder_mft = opened.decoder_mft;
        self.duration_ms = self.duration_ms.max(opened.duration_ms);
        if let Some(position_ms) = self.resume.reopen() {
            self.set_position(position_ms)?;
        }
        Ok(())
    }

    /// `IMFSourceReader::SetCurrentPosition` to `position_ms`.
    fn set_position(&mut self, position_ms: u64) -> Result<(), DecoderError> {
        // MSDN IMFSourceReader::SetCurrentPosition:
        //   `guidtimeformat` must point to a GUID that identifies the time
        //   format. Use a pointer to GUID_NULL for 100-ns units — the call
        //   dereferences the GUID, so a null pointer causes an access
        //   violation on release-mode MF.
        //
        //   `varPosition` must be a PROPVARIANT of type VT_I8 (or VT_UI8).
        //
        // We construct the PROPVARIANT manually as a 24-byte stack buffer
        // (vt=VT_I8 at offset 0, hVal at offset 8) rather than via
        // `windows::core::PROPVARIANT::from(i64)`. The wrapper type has a
        // `Drop` impl that calls `PropVariantClear` from ole32.dll. For
        // VT_I8 there is nothing to free and avoiding the wrapper keeps
        // the release-mode LTO path clean (prior retry of this fix left
        // MF in a state where `ReadSample` returned EOS immediately on
        // fresh decoders — see the 2026-04-22 worship-training deploy).
        // u64 → i64 → checked × 10_000. Overflow is theoretical (i64 range is
        // ~290 years in milliseconds; playback positions are minutes-to-hours)
        // but the explicit guards surface a clean Seek error rather than silently
        // wrapping to a negative position that MF would reject mid-decode.
        let position_signed = i64::try_from(position_ms).map_err(|_| {
            DecoderError::Seek(format!("position_ms {position_ms} exceeds i64::MAX"))
        })?;
        let position_100ns: i64 = position_signed.checked_mul(10_000).ok_or_else(|| {
            DecoderError::Seek(format!(
                "position_ms {position_ms} ms × 10_000 overflows i64 (100-ns units)"
            ))
        })?;
        const VT_I8: u16 = 20;
        let mut raw: [u64; 3] = [0; 3]; // 24 bytes, 8-byte aligned for i64
        let raw_ptr = raw.as_mut_ptr().cast::<u8>();
        unsafe {
            raw_ptr.cast::<u16>().write(VT_I8);
            raw_ptr.add(8).cast::<i64>().write(position_100ns);
        }
        let var_ptr = raw.as_ptr().cast::<windows::core::PROPVARIANT>();
        // GUID_NULL is the all-zero GUID; stack-allocated so the pointer is
        // valid for the duration of the call.
        let guid_null = windows::core::GUID::from_u128(0);
        unsafe {
            self.reader
                .SetCurrentPosition(&guid_null, var_ptr)
                .map_err(|e| DecoderError::Seek(format!("SetCurrentPosition: {e}")))?;
        }
        debug!(position_ms, "mf_reader: seek complete");
        Ok(())
    }
}

/// `CoInitializeEx` (STA) and `MFStartup` on the calling thread.
pub(super) fn com_startup() -> Result<(), DecoderError> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_err() {
            return Err(DecoderError::ComInit(format!("CoInitializeEx: {hr}")));
        }
        MFStartup(MF_API_VERSION, MFSTARTUP_NOSOCKET)
            .map_err(|e| DecoderError::ComInit(format!("MFStartup: {e}")))?;
    }
    Ok(())
}

/// A media type's `MF_MT_FRAME_SIZE` (0×0 when it has none).
pub(super) fn frame_size(media_type: &IMFMediaType) -> (u32, u32) {
    let size = unsafe { media_type.GetUINT64(&MF_MT_FRAME_SIZE) }.unwrap_or(0);
    ((size >> 32) as u32, size as u32)
}

impl MediaStream for MediaFoundationVideoReader {
    fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    fn seek(&mut self, position_ms: u64) -> Result<(), DecoderError> {
        self.resume.on_seek(position_ms);
        self.set_position(position_ms)
    }
}

impl VideoStream for MediaFoundationVideoReader {
    #[cfg_attr(test, mutants::skip)]
    fn next_frame(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        loop {
            let read = if std::mem::take(&mut self.inject_failure) {
                Err(DecoderError::ReadSample(
                    "a decode failure injected by a test".into(),
                ))
            } else {
                self.read_picture()
            };
            match read {
                Ok(Some(frame)) => {
                    self.resume.delivered(frame.timestamp_ms);
                    return Ok(Some(frame));
                }
                Ok(None) => return Ok(None),
                Err(e) => match self.gate.on_error(&e) {
                    OnDecodeError::ReopenSoftware => self.reopen_in_software(&e)?,
                    OnDecodeError::Propagate => return Err(e),
                },
            }
        }
    }

    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn frame_rate(&self) -> (u32, u32) {
        (self.frame_rate_num, self.frame_rate_den)
    }
}
