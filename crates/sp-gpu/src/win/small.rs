//! #279 P3b: draws a ring slot's small picture (Windows glue; the sizes and
//! the model are the pure `crate::small`).
//!
//! Media Foundation decodes through the same immediate context, from its own
//! threads. So the draws are recorded on a deferred context and executed as
//! one list with the context's state restored.

use std::sync::Arc;

use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BUFFER_DESC, D3D11_CPU_ACCESS_READ,
    D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_SUBRESOURCE_DATA, D3D11_USAGE_DEFAULT, D3D11_USAGE_IMMUTABLE,
    D3D11_USAGE_STAGING, D3D11_VIEWPORT, ID3D11Buffer, ID3D11CommandList, ID3D11Device,
    ID3D11DeviceContext, ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM};
use windows::core::s;

use super::failed;
use super::pipeline::{compile, created, raster};
use super::textures::{desc, map_rows_into, plane_view_desc, texture};
use crate::error::GpuError;
use crate::ring::ReadSmall;
use crate::small::{constants_bytes, planes, small_size};

const SHADER: &str = include_str!("../small.hlsl");

/// One plane: the slot's, what it is drawn into, and that one's CPU-readable
/// copy.
struct Plane {
    from: ID3D11ShaderResourceView,
    constants: ID3D11Buffer,
    drawn: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    staging: ID3D11Texture2D,
    size: (u32, u32),
    texel: usize,
}

/// A slot's small picture, for one picture size.
pub(super) struct SmallSlot {
    /// Reads the staging textures.
    context: ID3D11DeviceContext,
    pub(super) picture: (u32, u32),
    planes: Vec<Plane>,
}

/// Makes and draws the small pictures of one ring.
pub(super) struct SmallPass {
    device: ID3D11Device,
    immediate: ID3D11DeviceContext,
    deferred: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    raster: ID3D11RasterizerState,
}

impl SmallPass {
    pub(super) fn new(
        device: &ID3D11Device,
        immediate: &ID3D11DeviceContext,
    ) -> Result<Self, GpuError> {
        let source = (SHADER, s!("small.hlsl"));
        let code = compile(source, s!("vs_main"), s!("vs_5_0"), "small")?;
        let (mut vertex, mut pixel, mut deferred) = (None, None, None);
        // SAFETY: the bytecode is whole and outlives the call.
        unsafe { device.CreateVertexShader(&code, None, Some(&mut vertex)) }
            .map_err(|e| failed("CreateVertexShader (small)", &e))?;
        let code = compile(source, s!("ps_main"), s!("ps_5_0"), "small")?;
        // SAFETY: the bytecode is whole and outlives the call.
        unsafe { device.CreatePixelShader(&code, None, Some(&mut pixel)) }
            .map_err(|e| failed("CreatePixelShader (small)", &e))?;
        // SAFETY: a valid out-pointer.
        unsafe { device.CreateDeferredContext(0, Some(&mut deferred)) }
            .map_err(|e| failed("CreateDeferredContext (small)", &e))?;
        Ok(Self {
            device: device.clone(),
            immediate: immediate.clone(),
            deferred: created(deferred, "CreateDeferredContext (small)")?,
            vertex: created(vertex, "CreateVertexShader (small)")?,
            pixel: created(pixel, "CreatePixelShader (small)")?,
            raster: raster(device)?,
        })
    }

    /// The textures of `slot`'s small picture, for a `picture` of that size.
    pub(super) fn slot(
        &self,
        slot: &ID3D11Texture2D,
        picture: (u32, u32),
    ) -> Result<Arc<SmallSlot>, GpuError> {
        let sizes = planes(picture).into_iter().zip(planes(small_size(picture)));
        let formats = [(DXGI_FORMAT_R8_UNORM, 1), (DXGI_FORMAT_R8G8_UNORM, 2)];
        let mut made = Vec::with_capacity(formats.len());
        for ((from_size, size), (format, texel)) in sizes.zip(formats) {
            let (mut from, mut view) = (None, None);
            let plane = plane_view_desc(format);
            // SAFETY: the slot is an NV12 texture bound as a shader resource.
            unsafe {
                self.device
                    .CreateShaderResourceView(slot, Some(&plane), Some(&mut from))
            }
            .map_err(|e| failed("CreateShaderResourceView (small)", &e))?;
            let bind = D3D11_BIND_RENDER_TARGET.0 as u32;
            let drawn = desc(size.0, size.1, format, D3D11_USAGE_DEFAULT, bind, 0, 0);
            let drawn = texture(&self.device, &drawn)?;
            // SAFETY: a render target of this device, a valid out-pointer.
            unsafe {
                self.device
                    .CreateRenderTargetView(&drawn, None, Some(&mut view))
            }
            .map_err(|e| failed("CreateRenderTargetView (small)", &e))?;
            let read = D3D11_CPU_ACCESS_READ.0 as u32;
            let staging = desc(size.0, size.1, format, D3D11_USAGE_STAGING, 0, read, 0);
            made.push(Plane {
                from: created(from, "CreateShaderResourceView (small)")?,
                constants: self.constants(constants_bytes(from_size, size))?,
                view: created(view, "CreateRenderTargetView (small)")?,
                drawn,
                staging: texture(&self.device, &staging)?,
                size,
                texel,
            });
        }
        Ok(Arc::new(SmallSlot {
            context: self.immediate.clone(),
            picture,
            planes: made,
        }))
    }

    fn constants(&self, bytes: [u8; 16]) -> Result<ID3D11Buffer, GpuError> {
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: bytes.len() as u32,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..D3D11_BUFFER_DESC::default()
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: bytes.as_ptr().cast(),
            ..D3D11_SUBRESOURCE_DATA::default()
        };
        let mut buffer = None;
        // SAFETY: `bytes` holds the buffer's whole data and outlives the call.
        unsafe {
            self.device
                .CreateBuffer(&desc, Some(&data), Some(&mut buffer))
        }
        .map_err(|e| failed("CreateBuffer (small)", &e))?;
        created(buffer, "CreateBuffer (small)")
    }

    /// Queue the draws and the copies. The caller holds the slot's key.
    pub(super) fn draw(&self, small: &SmallSlot) -> Result<(), GpuError> {
        let context = &self.deferred;
        // SAFETY: every object is of this device and alive for the calls.
        unsafe {
            context.RSSetState(&self.raster);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
        }
        for plane in &small.planes {
            let viewport = D3D11_VIEWPORT {
                Width: plane.size.0 as f32,
                Height: plane.size.1 as f32,
                MaxDepth: 1.0,
                ..D3D11_VIEWPORT::default()
            };
            // SAFETY: as above.
            unsafe {
                context.OMSetRenderTargets(Some(&[Some(plane.view.clone())]), None);
                context.RSSetViewports(Some(&[viewport]));
                context.PSSetConstantBuffers(0, Some(&[Some(plane.constants.clone())]));
                context.PSSetShaderResources(0, Some(&[Some(plane.from.clone())]));
                context.Draw(3, 0);
                context.OMSetRenderTargets(None, None);
                context.CopyResource(&plane.staging, &plane.drawn);
            }
        }
        let mut list: Option<ID3D11CommandList> = None;
        // SAFETY: a valid out-pointer; the list is executed once, on the
        // device's own immediate context.
        unsafe {
            context
                .FinishCommandList(false, Some(&mut list))
                .map_err(|e| failed("FinishCommandList (small)", &e))?;
            let list = created(list, "FinishCommandList (small)")?;
            self.immediate.ExecuteCommandList(&list, true);
        }
        Ok(())
    }
}

impl ReadSmall for SmallSlot {
    fn read(&self, out: &mut Vec<u8>) -> bool {
        let flags = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
        self.planes.iter().enumerate().all(|(i, plane)| {
            let rows = (plane.size.0 as usize * plane.texel, plane.size.1 as usize);
            let error = |hresult| GpuError::from_hresult("Map (small)", hresult);
            map_rows_into(
                &self.context,
                &plane.staging,
                flags,
                rows,
                out,
                i == 0,
                error,
            )
            .is_ok()
        })
    }
}
