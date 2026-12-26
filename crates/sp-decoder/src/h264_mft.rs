//! #360: Media Foundation's H.264 decoder MFT (`CLSID_MSH264DecoderMFT`) as
//! an [`H264Decoder`]: one Annex B access unit in, its NV12 picture(s) out,
//! in low-latency mode (a picture per unit, no reorder delay). The output
//! surface is padded to whole macroblocks (1080 → 1088 rows); the visible
//! picture is cut out by the display aperture (`super::visible_nv12`,
//! `super::aperture_size`) — never the padded surface (a green strip).
//!
//! Windows-only glue, out of the Linux mutation gate (cfg(windows)); its
//! test decodes a real fixture on the Windows CI job
//! (`tests/h264_mft.rs`).

use std::time::{Duration, Instant};

use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264DecoderMFT, CODECAPI_AVLowLatencyMode, IMFMediaType, IMFSample, IMFTransform,
    MF_API_VERSION, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFSTARTUP_NOSOCKET, MFStartup,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};

use super::{DecodedPicture, H264Decoder, aperture_size, visible_nv12};

/// A unit given back (`MF_E_NOTACCEPTING`) is retried after the outputs
/// were drained, at most this often.
const MAX_INPUT_TRIES: usize = 4;
/// One unit gives at most this many pictures (a bound, never reached in
/// low-latency mode).
const MAX_OUTPUTS: usize = 16;

/// #364: the MFT decodes on threads of its own and can answer "need more
/// input" while they still work on the picture, in low-latency mode too: on a
/// busy PC 1 to 4 % of the first units, the picture 1-2 ms later. A phone that
/// stands still sends no further unit, so [`MftDecoder::decode`] asks again
/// for this long (one picture's time at 30 fps); a unit that holds no picture
/// costs it.
const PICTURE_WAIT: Duration = Duration::from_millis(33);
const PICTURE_POLL: Duration = Duration::from_millis(1);

/// See the module doc.
pub struct MftDecoder {
    mft: IMFTransform,
    /// The output surface: (stride, padded rows, visible width, visible
    /// height), read at each (re)negotiation.
    layout: (usize, usize, usize, usize),
    out_size: u32,
    provides_samples: bool,
}

// The MFT lives and is used on the one thread that made it (the share's
// decode thread); the seam's `Send` only lets the thread own it.
unsafe impl Send for MftDecoder {}

fn err(what: &str, e: windows::core::Error) -> String {
    format!("{what}: {e}")
}

impl MftDecoder {
    /// COM + Media Foundation on the calling thread, then the MFT with its
    /// H.264 in / NV12 out types.
    pub fn open() -> Result<Self, String> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if hr.is_err() {
                return Err(format!("CoInitializeEx: {hr}"));
            }
            MFStartup(MF_API_VERSION, MFSTARTUP_NOSOCKET).map_err(|e| err("MFStartup", e))?;
            let mft: IMFTransform =
                CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| err("CoCreateInstance(H.264 decoder)", e))?;
            if let Ok(attrs) = mft.GetAttributes() {
                let _ = attrs.SetUINT32(&CODECAPI_AVLowLatencyMode, 1);
            }
            let input = MFCreateMediaType().map_err(|e| err("MFCreateMediaType", e))?;
            input
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| err("input major type", e))?;
            input
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|e| err("input subtype", e))?;
            input
                .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(|e| err("input interlace", e))?;
            mft.SetInputType(0, &input, 0)
                .map_err(|e| err("SetInputType(H.264)", e))?;
            let mut decoder = Self {
                mft,
                layout: (0, 0, 0, 0),
                out_size: 0,
                provides_samples: false,
            };
            decoder.negotiate_output()?;
            decoder
                .mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|e| err("BEGIN_STREAMING", e))?;
            decoder
                .mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|e| err("START_OF_STREAM", e))?;
            Ok(decoder)
        }
    }

    /// Pick the NV12 output type and read its surface layout.
    fn negotiate_output(&mut self) -> Result<(), String> {
        unsafe {
            let mut index = 0;
            let chosen: IMFMediaType = loop {
                let t = self
                    .mft
                    .GetOutputAvailableType(0, index)
                    .map_err(|e| err("GetOutputAvailableType (no NV12)", e))?;
                if t.GetGUID(&MF_MT_SUBTYPE)
                    .is_ok_and(|g| g == MFVideoFormat_NV12)
                {
                    break t;
                }
                index += 1;
            };
            self.mft
                .SetOutputType(0, &chosen, 0)
                .map_err(|e| err("SetOutputType(NV12)", e))?;
            let current = self
                .mft
                .GetOutputCurrentType(0)
                .map_err(|e| err("GetOutputCurrentType", e))?;
            let size = current.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
            let (width, rows) = ((size >> 32) as usize, (size & 0xffff_ffff) as usize);
            let stride = current
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|s| (s as i32).unsigned_abs() as usize)
                .unwrap_or(width);
            let mut blob = [0u8; 16];
            let visible = current
                .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut blob, None)
                .ok()
                .and_then(|()| aperture_size(&blob))
                .map(|(w, h)| (w as usize, h as usize))
                .unwrap_or((width, rows));
            self.layout = (stride.max(width), rows, visible.0, visible.1);
            let info = self
                .mft
                .GetOutputStreamInfo(0)
                .map_err(|e| err("GetOutputStreamInfo", e))?;
            self.out_size = info.cbSize;
            self.provides_samples = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
        }
        Ok(())
    }

    fn input_sample(au: &[u8], ts_100ns: i64) -> Result<IMFSample, String> {
        unsafe {
            let buffer = MFCreateMemoryBuffer(au.len() as u32)
                .map_err(|e| err("MFCreateMemoryBuffer", e))?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            buffer
                .Lock(&mut ptr, None, None)
                .map_err(|e| err("input Lock", e))?;
            // SAFETY: the buffer was made `au.len()` bytes long; locked.
            std::ptr::copy_nonoverlapping(au.as_ptr(), ptr, au.len());
            buffer.Unlock().map_err(|e| err("input Unlock", e))?;
            buffer
                .SetCurrentLength(au.len() as u32)
                .map_err(|e| err("SetCurrentLength", e))?;
            let sample = MFCreateSample().map_err(|e| err("MFCreateSample", e))?;
            sample.AddBuffer(&buffer).map_err(|e| err("AddBuffer", e))?;
            sample
                .SetSampleTime(ts_100ns)
                .map_err(|e| err("SetSampleTime", e))?;
            Ok(sample)
        }
    }

    /// Every picture the MFT has now.
    fn drain(&mut self, out: &mut Vec<DecodedPicture>) -> Result<(), String> {
        for _ in 0..MAX_OUTPUTS {
            let given = if self.provides_samples {
                None
            } else {
                unsafe {
                    let buffer = MFCreateMemoryBuffer(self.out_size)
                        .map_err(|e| err("output MFCreateMemoryBuffer", e))?;
                    let sample = MFCreateSample().map_err(|e| err("output MFCreateSample", e))?;
                    sample
                        .AddBuffer(&buffer)
                        .map_err(|e| err("output AddBuffer", e))?;
                    Some(sample)
                }
            };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(given),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let result = unsafe { self.mft.ProcessOutput(0, &mut buffers, &mut status) };
            let sample = unsafe { std::mem::ManuallyDrop::take(&mut buffers[0].pSample) };
            drop(unsafe { std::mem::ManuallyDrop::take(&mut buffers[0].pEvents) });
            match result {
                Ok(()) => {
                    if let Some(sample) = sample {
                        out.push(self.read(&sample)?);
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.negotiate_output()?,
                Err(e) => return Err(err("ProcessOutput", e)),
            }
        }
        Ok(())
    }

    /// One output sample as its visible NV12 picture.
    fn read(&self, sample: &IMFSample) -> Result<DecodedPicture, String> {
        let (stride, rows, width, height) = self.layout;
        unsafe {
            let ts_100ns = sample.GetSampleTime().unwrap_or(0);
            let buffer = sample
                .ConvertToContiguousBuffer()
                .map_err(|e| err("ConvertToContiguousBuffer", e))?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len = 0u32;
            buffer
                .Lock(&mut ptr, None, Some(&mut len))
                .map_err(|e| err("output Lock", e))?;
            // SAFETY: locked, `len` valid bytes until the Unlock below.
            let src = std::slice::from_raw_parts(ptr, len as usize);
            let picture = visible_nv12(src, stride, rows, width, height);
            let _ = buffer.Unlock();
            let nv12 = picture.ok_or_else(|| {
                format!("a surface of {len} bytes does not hold {width}x{height} at stride {stride}, {rows} rows")
            })?;
            Ok(DecodedPicture {
                nv12,
                width: width as u32,
                height: height as u32,
                ts_100ns,
            })
        }
    }
}

impl H264Decoder for MftDecoder {
    fn decode(&mut self, au: &[u8], ts_100ns: i64) -> Result<Vec<DecodedPicture>, String> {
        let sample = Self::input_sample(au, ts_100ns)?;
        let mut out = Vec::new();
        for _ in 0..MAX_INPUT_TRIES {
            match unsafe { self.mft.ProcessInput(0, &sample, 0) } {
                Ok(()) => {
                    let given = Instant::now();
                    self.drain(&mut out)?;
                    // Its own picture: one a slow unit before it left inside
                    // comes out first.
                    let came = |out: &[DecodedPicture]| out.iter().any(|p| p.ts_100ns == ts_100ns);
                    while !came(&out) && given.elapsed() < PICTURE_WAIT {
                        std::thread::sleep(PICTURE_POLL);
                        self.drain(&mut out)?;
                    }
                    return Ok(out);
                }
                Err(e) if e.code() == MF_E_NOTACCEPTING => self.drain(&mut out)?,
                Err(e) => return Err(err("ProcessInput", e)),
            }
        }
        Err("the decoder kept refusing input".to_string())
    }
}

#[cfg(test)]
#[path = "h264_mft_tests.rs"]
mod tests;
