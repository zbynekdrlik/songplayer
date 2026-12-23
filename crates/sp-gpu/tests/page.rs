//! #415 on WARP: a page's shared, keyed texture, as the page host makes it,
//! is read as NV12 within one code of the model (`sp_gpu::page::reference`),
//! in both pixel orders; a texture its host holds is passed over.

#![cfg(windows)]

use std::ffi::c_void;

use sp_gpu::PageReader;
use sp_gpu::page::{PAGE_TOLERANCE, reference};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX,
    D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIKeyedMutex, IDXGIResource1,
};
use windows::core::{Interface, PCWSTR};

const SIZE: (u32, u32) = (322, 180);

fn pixels(seed: u32) -> Vec<[u8; 3]> {
    let (w, h) = SIZE;
    let at = |i: u32| {
        let (x, y) = (i % w, i / w);
        [
            (x * 3 + seed) as u8,
            (y * 5) as u8,
            (x * y + seed * 7) as u8,
        ]
    };
    (0..w * h).map(at).collect()
}

fn shared(
    reader: &PageReader,
    format: DXGI_FORMAT,
    pixels: &[[u8; 3]],
) -> (ID3D11Texture2D, HANDLE) {
    let bytes: Vec<u8> = pixels
        .iter()
        .flat_map(|&[r, g, b]| match format {
            DXGI_FORMAT_B8G8R8A8_UNORM => [b, g, r, 255],
            _ => [r, g, b, 255],
        })
        .collect();
    let desc = D3D11_TEXTURE2D_DESC {
        Width: SIZE.0,
        Height: SIZE.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0)
            as u32,
        ..D3D11_TEXTURE2D_DESC::default()
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: bytes.as_ptr().cast(),
        SysMemPitch: SIZE.0 * 4,
        SysMemSlicePitch: 0,
    };
    let mut made = None;
    // SAFETY: `bytes` holds the rows the description names; the out-pointers
    // are valid, the handle is closed by the test.
    unsafe {
        let device = reader.device();
        device
            .CreateTexture2D(&desc, Some(&data), Some(&mut made))
            .expect("a shared texture");
        let made: ID3D11Texture2D = made.expect("a texture");
        let resource: IDXGIResource1 = made.cast().expect("IDXGIResource1");
        let access = (DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE).0;
        let handle = resource
            .CreateSharedHandle(None, access, PCWSTR::null())
            .expect("its handle");
        (made, handle)
    }
}

#[test]
fn both_pixel_orders_read_as_the_model_and_a_held_texture_is_passed_over() {
    let mut reader = PageReader::new_warp().expect("WARP");
    let mut out = vec![1u8];
    assert!(reader.read(0, &mut out).is_err(), "nothing opened yet");
    for format in [DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM] {
        let pictures = [pixels(1), pixels(90)];
        let made: Vec<_> = pictures
            .iter()
            .map(|p| shared(&reader, format, p))
            .collect();
        let handles: Vec<*mut c_void> = made.iter().map(|m| m.1.0).collect();
        assert_eq!(reader.open(&handles), Ok(SIZE));
        for (slot, picture) in pictures.iter().enumerate() {
            assert_eq!(reader.read(slot, &mut out), Ok(true));
            let want = reference(picture, SIZE.0 as usize);
            assert_eq!(out.len(), want.len());
            let worst = out.iter().zip(&want).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(worst <= Some(PAGE_TOLERANCE), "off by {worst:?} codes");
        }
        assert!(reader.read(2, &mut out).is_err(), "no such texture");
        let lock: IDXGIKeyedMutex = made[0].0.cast().expect("its mutex");
        // SAFETY: plain calls on a live object.
        unsafe { lock.AcquireSync(0, 0) }.expect("the host takes it");
        assert_eq!(reader.read(0, &mut out), Ok(false));
        unsafe { lock.ReleaseSync(0) }.expect("the host gives it back");
        assert_eq!(reader.read(0, &mut out), Ok(true));
        for (_, handle) in made {
            // SAFETY: made above, closed once.
            unsafe { CloseHandle(handle) }.expect("closing");
        }
    }
}
