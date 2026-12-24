//! A picture that comes as a shared Direct3D 11 texture. It is valid only
//! inside CEF's callback and has no lock, so it is copied to a texture of our
//! own, and the copy has ended, before the callback returns.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use sp_web_trial::picture::{Pixels, check_part};
use windows::Win32::Foundation::{BOOL, HANDLE, HMODULE, S_OK};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice,
    ID3D11Device, ID3D11Device1, ID3D11DeviceContext, ID3D11Query, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::core::Interface;

use crate::paint;
use crate::state::Shared;

/// A copy that takes longer is a fault of the GPU or its driver.
const COPY_LIMIT: Duration = Duration::from_millis(500);

thread_local! {
    /// Only CEF's UI thread paints; the device lives there until [`close`].
    static GPU: RefCell<Option<Gpu>> = const { RefCell::new(None) };
}

pub struct Gpu {
    pub device: ID3D11Device1,
    pub context: ID3D11DeviceContext,
    done: ID3D11Query,
    adapter: String,
    /// `LUID.HighPart << 32 | LUID.LowPart`.
    pub luid: i64,
    copy: Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)>,
}

/// Take the picture behind `handle`, which CEF closes after this returns.
pub fn take(shared: &Shared, handle: *mut std::ffi::c_void, at: Instant) {
    let result = GPU.with_borrow_mut(|slot| {
        let handle = HANDLE(handle);
        let gpu = match slot {
            Some(gpu) => gpu,
            none => none.insert(Gpu::for_texture(handle)?),
        };
        let start = Instant::now();
        gpu.copy(handle)?;
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        shared.change(|s| {
            s.texture_copy_ms.push(ms);
            if s.texture_adapter.is_none() {
                s.texture_adapter = Some(gpu.adapter.clone());
            }
        });
        paint::take(shared, gpu, at);
        Ok::<(), String>(())
    });
    if let Err(e) = result {
        shared.problem(format!("a picture's texture: {e}"));
    }
}

/// Let the GPU go, on the thread that used it and before that thread ends.
pub fn close() {
    GPU.with_borrow_mut(|slot| *slot = None);
}

impl Gpu {
    /// The texture opens only on the adapter it was made on: try each.
    pub fn for_texture(handle: HANDLE) -> Result<Self, String> {
        Self::first(|gpu| gpu.open(handle).map(|_| ()))
    }

    /// The first adapter that `fits`.
    pub fn first(fits: impl Fn(&Self) -> windows::core::Result<()>) -> Result<Self, String> {
        let mut tried = Vec::new();
        // SAFETY: plain DXGI calls; every object is reference counted.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(|e| e.to_string())?;
        for i in 0.. {
            // SAFETY: as above; past the last adapter this is an error.
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else {
                break;
            };
            // SAFETY: as above.
            let desc = unsafe { adapter.GetDesc1() }.map_err(|e| e.to_string())?;
            let end = desc.Description.iter().position(|&c| c == 0);
            let name = String::from_utf16_lossy(&desc.Description[..end.unwrap_or(128)]);
            let luid = desc.AdapterLuid;
            let luid = i64::from(luid.HighPart) << 32 | i64::from(luid.LowPart);
            let gpu = adapter
                .cast()
                .and_then(|a| Self::on_adapter(&a, name.clone(), luid))
                .and_then(|gpu| fits(&gpu).map(|()| gpu));
            match gpu {
                Ok(gpu) => return Ok(gpu),
                Err(e) => tried.push(format!("{name}: {e}")),
            }
        }
        Err(format!("no adapter does it ({})", tried.join("; ")))
    }

    fn on_adapter(
        adapter: &windows::Win32::Graphics::Dxgi::IDXGIAdapter,
        name: String,
        luid: i64,
    ) -> windows::core::Result<Self> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let mut done: Option<ID3D11Query> = None;
        let missing = || windows::core::Error::from(windows::Win32::Foundation::E_POINTER);
        // SAFETY: the out-pointers are valid; a named adapter needs the
        // driver type UNKNOWN.
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device: ID3D11Device1 = device.ok_or_else(missing)?.cast()?;
            let query = D3D11_QUERY_DESC {
                Query: D3D11_QUERY_EVENT,
                MiscFlags: 0,
            };
            device.CreateQuery(&query, Some(&mut done))?;
            Ok(Self {
                device,
                context: context.ok_or_else(missing)?,
                done: done.ok_or_else(missing)?,
                adapter: name,
                luid,
                copy: None,
            })
        }
    }

    pub fn open(&self, handle: HANDLE) -> windows::core::Result<ID3D11Texture2D> {
        // SAFETY: CEF keeps the handle open for the whole callback.
        unsafe { self.device.OpenSharedResource1(handle) }
    }

    pub fn texture(&self, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D, String> {
        let mut out = None;
        // SAFETY: `desc` is whole and `out` is a valid out-pointer.
        unsafe { self.device.CreateTexture2D(desc, None, Some(&mut out)) }
            .map_err(|e| format!("making a texture: {e}"))?;
        out.ok_or_else(|| "making a texture gave none".to_string())
    }

    fn copy(&mut self, handle: HANDLE) -> Result<(), String> {
        let theirs = self.open(handle).map_err(|e| format!("opening it: {e}"))?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `desc` is a valid out-pointer.
        unsafe { theirs.GetDesc(&mut desc) };
        if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM && desc.Format != DXGI_FORMAT_R8G8B8A8_UNORM {
            return Err(format!("the format {:?} is not known", desc.Format));
        }
        let same = |d: &D3D11_TEXTURE2D_DESC| {
            (d.Width, d.Height, d.Format) == (desc.Width, desc.Height, desc.Format)
        };
        let ours = match &self.copy {
            Some((texture, d)) if same(d) => texture.clone(),
            _ => {
                let own = D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: 0,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                    ..desc
                };
                let texture = self.texture(&own)?;
                self.copy = Some((texture.clone(), own));
                texture
            }
        };
        // SAFETY: both textures are of this device, with the same size and
        // format.
        unsafe {
            self.context.CopyResource(&ours, &theirs);
        }
        self.finish()
    }

    /// Wait until the GPU has done everything it was given.
    pub fn finish(&self) -> Result<(), String> {
        // SAFETY: the query is of this device; `ended` is a BOOL, the result
        // of an event query.
        unsafe {
            self.context.End(&self.done);
            self.context.Flush();
            let start = Instant::now();
            loop {
                let mut ended = BOOL(0);
                let result = (Interface::vtable(&self.context).GetData)(
                    self.context.as_raw(),
                    self.done.as_raw(),
                    (&raw mut ended).cast(),
                    size_of::<BOOL>() as u32,
                    0,
                );
                if result == S_OK && ended.as_bool() {
                    return Ok(());
                }
                result.ok().map_err(|e| format!("copying it: {e}"))?;
                if start.elapsed() > COPY_LIMIT {
                    return Err(format!("its copy took over {} ms", COPY_LIMIT.as_millis()));
                }
                std::thread::yield_now();
            }
        }
    }
}

impl Pixels for Gpu {
    fn size(&self) -> (u32, u32) {
        self.copy
            .as_ref()
            .map_or((0, 0), |(_, d)| (d.Width, d.Height))
    }

    fn part(&mut self, x: u32, y: u32, width: u32, height: u32) -> Result<Vec<u8>, String> {
        check_part(self.size(), x, y, width, height)?;
        let (ours, desc) = self.copy.clone().ok_or("no picture was copied")?;
        let staging = self.texture(&D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: desc.Format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        })?;
        let from = D3D11_BOX {
            left: x,
            top: y,
            front: 0,
            right: x + width,
            bottom: y + height,
            back: 1,
        };
        let mut out = Vec::with_capacity((width * height * 4) as usize);
        // SAFETY: the box lies inside `ours`; the mapped rows are `RowPitch`
        // apart, each at least `width * 4` bytes, until `Unmap`.
        unsafe {
            self.context
                .CopySubresourceRegion(&staging, 0, 0, 0, 0, &ours, 0, Some(&from));
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))
                .map_err(|e| format!("reading it: {e}"))?;
            for row in 0..height as usize {
                let line = map.pData.cast::<u8>().add(row * map.RowPitch as usize);
                out.extend_from_slice(std::slice::from_raw_parts(line, width as usize * 4));
            }
            self.context.Unmap(&staging, 0);
        }
        if desc.Format == DXGI_FORMAT_R8G8B8A8_UNORM {
            for px in out.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
        }
        Ok(out)
    }
}
