//! #415: reads a web page's shared texture as NV12 (Windows glue; the
//! conversion's model is the pure `crate::page`).
//!
//! The device lies on the adapter the page host names, the only one that can
//! open its textures. A picture is two small draws and two copies; the map
//! waits for them. The texture's keyed mutex is held only until they are
//! queued: Direct3D keeps the order across the two devices.

use std::ffi::c_void;

use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING, D3D11_VIEWPORT, ID3D11Buffer, ID3D11Device, ID3D11Device1,
    ID3D11DeviceContext, ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM,
};
use windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex;
use windows::core::{Interface, PCSTR, s};

use super::device::{Device, DeviceUse, create_on_luid, create_warp};
use super::failed;
use super::pipeline::{compile, created, raster};
use super::textures::{desc, map_rows_into, shader_view, texture};
use super::uyvy::constants;
use crate::error::GpuError;
use crate::page::chroma_size;

const SHADER: &str = include_str!("../page.hlsl");
/// The host copies a picture in well under this; it never holds a texture
/// longer.
const LOCK_MS: u32 = 20;

/// One plane: what it is drawn into, and its CPU-readable copy.
struct Plane {
    drawn: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    staging: ID3D11Texture2D,
    size: (u32, u32),
    texel: usize,
}

/// The page's textures as this device opened them.
struct Opened {
    slots: Vec<(ID3D11ShaderResourceView, IDXGIKeyedMutex)>,
    planes: [Plane; 2],
}

fn code(entry: PCSTR, model: PCSTR) -> Result<Vec<u8>, GpuError> {
    compile((SHADER, s!("page.hlsl")), entry, model, "page")
}

fn pixel(device: &ID3D11Device, entry: PCSTR) -> Result<ID3D11PixelShader, GpuError> {
    let code = code(entry, s!("ps_5_0"))?;
    let mut shader = None;
    // SAFETY: the bytecode is whole and outlives the call.
    unsafe { device.CreatePixelShader(&code, None, Some(&mut shader)) }
        .map_err(|e| failed("CreatePixelShader (page)", &e))?;
    created(shader, "CreatePixelShader (page)")
}

/// Reads the pictures of one page. Used on one thread.
pub struct PageReader {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    /// The luma's and the chroma's. Compiled once for the device: a page makes
    /// new textures while it plays.
    pixel: [ID3D11PixelShader; 2],
    raster: ID3D11RasterizerState,
    constants: ID3D11Buffer,
    opened: Option<Opened>,
}

impl PageReader {
    /// On the adapter of `luid` (`HighPart << 32 | LowPart`).
    pub fn new(luid: i64) -> Result<Self, GpuError> {
        Self::on(create_on_luid(luid, DeviceUse::Page)?)
    }

    /// On WARP, for the tests.
    pub fn new_warp() -> Result<Self, GpuError> {
        Self::on(create_warp(DeviceUse::Page)?.0)
    }

    fn on((device, context): Device) -> Result<Self, GpuError> {
        let code = code(s!("vs_main"), s!("vs_5_0"))?;
        let mut vertex = None;
        // SAFETY: the bytecode is whole and outlives the call.
        unsafe { device.CreateVertexShader(&code, None, Some(&mut vertex)) }
            .map_err(|e| failed("CreateVertexShader (page)", &e))?;
        Ok(Self {
            vertex: created(vertex, "CreateVertexShader (page)")?,
            pixel: [
                pixel(&device, s!("ps_luma"))?,
                pixel(&device, s!("ps_chroma"))?,
            ],
            raster: raster(&device)?,
            constants: constants(&device)?,
            device,
            context,
            opened: None,
        })
    }

    /// The device, for a test that makes textures on the same adapter.
    #[doc(hidden)]
    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    /// Open the page's textures (NT handles of this process), all of one
    /// size: `(width, height)`.
    pub fn open(&mut self, handles: &[*mut c_void]) -> Result<(u32, u32), GpuError> {
        self.opened = None;
        let device: ID3D11Device1 = self
            .device
            .cast()
            .map_err(|e| failed("ID3D11Device1", &e))?;
        let mut slots = Vec::with_capacity(handles.len());
        let mut size = None;
        for handle in handles {
            // SAFETY: an open handle of this process, alive for the call.
            let shared: ID3D11Texture2D = unsafe { device.OpenSharedResource1(HANDLE(*handle)) }
                .map_err(|e| failed("OpenSharedResource1 (page)", &e))?;
            let mut made = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: `made` is a valid out-pointer.
            unsafe { shared.GetDesc(&mut made) };
            let of = (made.Width, made.Height);
            if *size.get_or_insert(of) != of {
                return Err(GpuError::NoObject {
                    call: "a page's textures (of two sizes)",
                });
            }
            let lock = shared.cast().map_err(|e| failed("IDXGIKeyedMutex", &e))?;
            slots.push((shader_view(&self.device, &shared)?, lock));
        }
        let size = size.ok_or(GpuError::NoObject {
            call: "a page's textures (none)",
        })?;
        let chroma = chroma_size(size.0, size.1)?;
        self.opened = Some(Opened {
            slots,
            planes: [
                self.plane(size, DXGI_FORMAT_R8_UNORM, 1)?,
                self.plane(chroma, DXGI_FORMAT_R8G8_UNORM, 2)?,
            ],
        });
        Ok(size)
    }

    fn plane(
        &self,
        size: (u32, u32),
        format: DXGI_FORMAT,
        texel: usize,
    ) -> Result<Plane, GpuError> {
        let bind = D3D11_BIND_RENDER_TARGET.0 as u32;
        let drawn = desc(size.0, size.1, format, D3D11_USAGE_DEFAULT, bind, 0, 0);
        let drawn = texture(&self.device, &drawn)?;
        let mut view = None;
        // SAFETY: `view` is a valid out-pointer, the texture a render target.
        unsafe {
            self.device
                .CreateRenderTargetView(&drawn, None, Some(&mut view))
        }
        .map_err(|e| failed("CreateRenderTargetView (page)", &e))?;
        let read = D3D11_CPU_ACCESS_READ.0 as u32;
        let staging = desc(size.0, size.1, format, D3D11_USAGE_STAGING, 0, read, 0);
        Ok(Plane {
            view: created(view, "CreateRenderTargetView (page)")?,
            drawn,
            staging: texture(&self.device, &staging)?,
            size,
            texel,
        })
    }

    /// The picture in texture `slot` as packed NV12 into `out` (cleared).
    /// `false`: the host holds it now, the next one comes.
    pub fn read(&self, slot: usize, out: &mut Vec<u8>) -> Result<bool, GpuError> {
        let no_slot = GpuError::NoObject {
            call: "a page's picture (no such texture)",
        };
        let opened = self.opened.as_ref().ok_or(no_slot.clone())?;
        let (page, lock) = opened.slots.get(slot).ok_or(no_slot)?;
        // SAFETY: a live object. The raw result: `windows` takes WAIT_TIMEOUT
        // for a success.
        let taken = unsafe { (Interface::vtable(lock).AcquireSync)(lock.as_raw(), 0, LOCK_MS) };
        match taken.0 as u32 {
            0 => {}
            timeout if timeout == WAIT_TIMEOUT.0 => return Ok(false),
            other => return Err(GpuError::from_hresult("AcquireSync (page)", other)),
        }
        for (plane, shader) in opened.planes.iter().zip(&self.pixel) {
            self.draw(page, plane, shader);
        }
        // SAFETY: taken above.
        unsafe { lock.ReleaseSync(0) }.map_err(|e| failed("ReleaseSync (page)", &e))?;
        for (i, plane) in opened.planes.iter().enumerate() {
            let rows = (plane.size.0 as usize * plane.texel, plane.size.1 as usize);
            let error = |hresult| GpuError::from_hresult("Map (page)", hresult);
            map_rows_into(&self.context, &plane.staging, 0, rows, out, i == 0, error)?;
        }
        Ok(true)
    }

    fn draw(&self, page: &ID3D11ShaderResourceView, plane: &Plane, shader: &ID3D11PixelShader) {
        let context = &self.context;
        let viewport = D3D11_VIEWPORT {
            Width: plane.size.0 as f32,
            Height: plane.size.1 as f32,
            MaxDepth: 1.0,
            ..D3D11_VIEWPORT::default()
        };
        // SAFETY: every object is of this device and lives in `self`; the
        // page's texture is unbound before its mutex is given back.
        unsafe {
            context.OMSetRenderTargets(Some(&[Some(plane.view.clone())]), None);
            context.OMSetBlendState(None, None, u32::MAX);
            context.RSSetViewports(Some(&[viewport]));
            context.RSSetState(&self.raster);
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(shader, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.PSSetShaderResources(0, Some(&[Some(page.clone())]));
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
            context.CopyResource(&plane.staging, &plane.drawn);
        }
    }
}
