//! Reads a page's newest picture as the program will: opens the shared texture
//! on its adapter, takes its keyed mutex, copies, gives it back.

use std::os::windows::io::AsRawHandle;

use sp_server::web_host::feed::Shown;
use sp_web::protocol::Pixels;
use windows::Win32::Foundation::{HANDLE, HMODULE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device1, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1, IDXGIKeyedMutex,
};
use windows::core::Interface;

/// The colour of one pixel, red first.
pub fn pixel(shown: &Shown, x: u32, y: u32) -> Result<[u8; 3], String> {
    let set = &shown.textures;
    let bytes = read(shown, x, y).map_err(|e| format!("reading a picture: {e}"))?;
    let [a, b, c, _] = bytes;
    Ok(match set.pixels {
        Pixels::Bgra8 => [c, b, a],
        Pixels::Rgba8 => [a, b, c],
    })
}

fn adapter(luid: i64) -> windows::core::Result<IDXGIAdapter> {
    // SAFETY: plain DXGI calls; the end of the list is an error.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut i = 0;
        loop {
            let adapter = factory.EnumAdapters1(i)?;
            let l = adapter.GetDesc1()?.AdapterLuid;
            if i64::from(l.HighPart) << 32 | i64::from(l.LowPart) == luid {
                return adapter.cast();
            }
            i += 1;
        }
    }
}

fn read(shown: &Shown, x: u32, y: u32) -> windows::core::Result<[u8; 4]> {
    let none = || windows::core::Error::from(windows::Win32::Foundation::E_POINTER);
    let (mut device, mut context) = (None, None);
    let adapter = adapter(shown.textures.adapter)?;
    let handle = HANDLE(shown.textures.textures[shown.slot].as_raw_handle());
    // SAFETY: valid out-pointers; the handle is open while `shown` lives; the
    // mapped pixel is read before `Unmap`.
    unsafe {
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device: ID3D11Device1 = device.ok_or_else(none)?.cast()?;
        let context = context.ok_or_else(none)?;
        let texture: ID3D11Texture2D = device.OpenSharedResource1(handle)?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        let one = D3D11_TEXTURE2D_DESC {
            Width: 1,
            Height: 1,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..desc
        };
        let mut staging = None;
        device.CreateTexture2D(&one, None, Some(&mut staging))?;
        let staging = staging.ok_or_else(none)?;
        let from = D3D11_BOX {
            left: x,
            top: y,
            front: 0,
            right: x + 1,
            bottom: y + 1,
            back: 1,
        };
        let lock: IDXGIKeyedMutex = texture.cast()?;
        lock.AcquireSync(0, 2000)?;
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, &texture, 0, Some(&from));
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        let mapped = context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map));
        lock.ReleaseSync(0)?;
        mapped?;
        let pixel = *map.pData.cast::<[u8; 4]>();
        context.Unmap(&staging, 0);
        Ok(pixel)
    }
}
