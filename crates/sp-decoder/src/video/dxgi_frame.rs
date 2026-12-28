//! A picture the GPU decoded, copied from its DXGI surface into the
//! pipeline's ring (#223 S3b, #279 P3a).
//!
//! A DXVA decoder hands each picture over as a sample with one
//! `MFCreateDXGISurfaceBuffer` buffer over a slice of its `D3D11_BIND_DECODER`
//! texture array: an `IMFDXGIBuffer` (the texture and the slice).
//! [`DxgiSurface::copy_into`] copies that slice (`GetResource` +
//! `GetSubresourceIndex`) into a slot of the pipeline's ring
//! (`sp_gpu::ProducerGpu::copy_from`): no byte comes to RAM. The texture's
//! bind flags say whether the picture came out of the GPU decoder
//! (`hw_decode::DecodePath::of_picture`: `D3D11_BIND_DECODER`); a picture of
//! a file opened scaled (#282) lies in the video processor's texture and
//! counts as the GPU's (`DecodePath::of_surface`).
//!
//! `copy_texture_as_decoded_sample` (doc-hidden) runs that copy on a slice
//! of a texture array the caller made, wrapped the way a decoder wraps its
//! output: the Windows CI test, where no GPU decoder exists.

use std::ffi::c_void;

use sp_gpu::{GpuFrame, ProducerGpu};
use windows::Win32::Foundation::FALSE;
use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::{
    IMFDXGIBuffer, IMFSample, MFCreateDXGISurfaceBuffer, MFCreateSample,
};
use windows::core::Interface;

use crate::error::DecoderError;
use crate::hw_decode::DecodePath;

/// A sample's picture in a DXGI surface: its one buffer.
pub(super) struct DxgiSurface {
    dxgi: IMFDXGIBuffer,
}

impl DxgiSurface {
    /// The sample's picture when its one buffer is a DXGI surface (the GPU
    /// decoded it), `None` when Media Foundation handed it over in system
    /// memory (decoded in software, also on the D3D path). A DXVA sample has
    /// exactly one buffer; any other count is read the software way.
    pub(super) fn of(sample: &IMFSample) -> Result<Option<Self>, DecoderError> {
        let count = unsafe { sample.GetBufferCount() }
            .map_err(|e| DecoderError::BufferLock(format!("GetBufferCount: {e}")))?;
        if count != 1 {
            return Ok(None);
        }
        let buffer = unsafe { sample.GetBufferByIndex(0) }
            .map_err(|e| DecoderError::BufferLock(format!("GetBufferByIndex: {e}")))?;
        let Ok(dxgi) = buffer.cast::<IMFDXGIBuffer>() else {
            return Ok(None);
        };
        Ok(Some(Self { dxgi }))
    }

    /// #279 P3a: copy the `width`×`height` picture into a slot of
    /// `producer`'s ring (the texture and the slice the decoder wrote), and
    /// say where it came from (`scaled`: the file was opened scaled to the
    /// decode cap, #282). A refused picture, a ring full past its bound or
    /// dead, or a lost producer device is a decode error (`BufferLock`):
    /// the reader then reopens the file in software (`FallbackGate`).
    pub(super) fn copy_into(
        &self,
        producer: &ProducerGpu,
        width: u32,
        height: u32,
        scaled: bool,
    ) -> Result<(GpuFrame, DecodePath), DecoderError> {
        let (texture, desc) = surface_texture(&self.dxgi)?;
        let subresource = unsafe { self.dxgi.GetSubresourceIndex() }.map_err(|e| {
            DecoderError::BufferLock(format!("IMFDXGIBuffer::GetSubresourceIndex: {e}"))
        })?;
        let frame = producer
            .copy_from(&texture, subresource, (width, height))
            .map_err(|e| DecoderError::BufferLock(format!("GPU ring: {e}")))?;
        Ok((frame, DecodePath::of_surface(desc.BindFlags, scaled)))
    }
}

/// The texture behind a DXGI buffer and its description.
fn surface_texture(
    dxgi: &IMFDXGIBuffer,
) -> Result<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC), DecoderError> {
    let mut raw: *mut c_void = std::ptr::null_mut();
    unsafe { dxgi.GetResource(&ID3D11Texture2D::IID, &mut raw) }
        .map_err(|e| DecoderError::BufferLock(format!("IMFDXGIBuffer::GetResource: {e}")))?;
    if raw.is_null() {
        return Err(DecoderError::BufferLock(
            "IMFDXGIBuffer::GetResource gave no texture".into(),
        ));
    }
    // SAFETY: GetResource returned an AddRef'd ID3D11Texture2D (the IID we
    // asked for); `from_raw` takes that reference and releases it on drop.
    let texture = unsafe { ID3D11Texture2D::from_raw(raw) };
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    Ok((texture, desc))
}

/// #279 P3a: copy subresource `subresource` of `texture` (a texture of
/// `producer`'s device: a decoder's array, made by the caller) into
/// `producer`'s ring as a `width`×`height` picture, wrapped the way a DXVA
/// decoder wraps its output (`MFCreateDXGISurfaceBuffer` of that
/// subresource in an `MFCreateSample` sample): the same `DxgiSurface::of` +
/// `DxgiSurface::copy_into` a GPU-resident reader's picture takes. For the Windows CI test of the path (no GPU decoder there); not for
/// production.
#[doc(hidden)]
pub fn copy_texture_as_decoded_sample(
    producer: &ProducerGpu,
    texture: &ID3D11Texture2D,
    subresource: u32,
    width: u32,
    height: u32,
) -> Result<(GpuFrame, DecodePath), DecoderError> {
    super::mf_reader::com_startup()?;
    let buffer =
        unsafe { MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, subresource, FALSE) }
            .map_err(|e| DecoderError::BufferLock(format!("MFCreateDXGISurfaceBuffer: {e}")))?;
    let sample = unsafe { MFCreateSample() }
        .map_err(|e| DecoderError::BufferLock(format!("MFCreateSample: {e}")))?;
    unsafe { sample.AddBuffer(&buffer) }
        .map_err(|e| DecoderError::BufferLock(format!("IMFSample::AddBuffer: {e}")))?;
    let surface = DxgiSurface::of(&sample)?.ok_or_else(|| {
        DecoderError::BufferLock("the wrapped texture is not a DXGI surface".into())
    })?;
    surface.copy_into(producer, width, height, false)
}
