//! #279 P3a: the picture in a DXGI surface, a child module of
//! `mf_reader.rs` (split out for the 1000-line cap; as a child it reaches
//! the reader's private fields): copied into a slot of the pipeline's ring
//! (`DxgiSurface::copy_into`), at the size `hw_decode::visible_size` cuts
//! it to. No bytes are read back.

use sp_core::nv12::nv12_chroma_row;
use sp_gpu::GpuFrame;
use windows::Win32::Media::MediaFoundation::IMFMediaType;

use super::{MediaFoundationVideoReader, VIDEO_STREAM, frame_size};
use crate::error::DecoderError;
use crate::hw_decode::{DecodePath, visible_size};
use crate::video::dxgi_frame::DxgiSurface;
use crate::video::hw_session::HwSession;

/// A picture as the reader hands it over: its bytes (empty on the GPU),
/// width, height, stride, path, and the ring frame it lies in (on the GPU).
pub(super) type Picture = (Vec<u8>, u32, u32, u32, DecodePath, Option<GpuFrame>);

impl MediaFoundationVideoReader {
    /// The picture in `surface`, copied into `session`'s producer ring at
    /// the size the current type gives (`visible_size`: never the decoder's
    /// padded rows). Its stride is one chroma row, as a CPU picture of that
    /// size would have.
    pub(super) fn surface_picture(
        &self,
        surface: &DxgiSurface,
        session: &HwSession,
    ) -> Result<Picture, DecoderError> {
        let media_type: IMFMediaType = unsafe {
            self.reader
                .GetCurrentMediaType(VIDEO_STREAM)
                .map_err(|e| DecoderError::ReadSample(e.to_string()))?
        };
        let (width, height) = visible_size(frame_size(&media_type), self.reference);
        let scaled = self.scaled_from.is_some();
        let (frame, path) = surface.copy_into(session.producer(), width, height, scaled)?;
        // A chroma row of a picture the ring took fits a `u32` (≤ 16384).
        let stride = nv12_chroma_row(width) as u32;
        Ok((Vec::new(), width, height, stride, path, Some(frame)))
    }
}
