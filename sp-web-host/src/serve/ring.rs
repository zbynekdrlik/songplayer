//! A page's pictures in textures that SongPlayer opens too
//! (`sp_web::protocol::Textures`). CEF's own texture is valid only inside its
//! callback, so each picture is copied, and the copy has ended before the
//! callback returns. A texture SongPlayer holds is never waited for.
//!
//! Everything here is on CEF's UI thread, the only one that paints.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use sp_web::protocol::{Event, Page, Picture, Pixels, Textures};
use sp_web::slots::{Slots, on_page};
use sp_web::win::Owned;
use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
    D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIKeyedMutex, IDXGIResource1,
};
use windows::core::{Interface, PCWSTR};

use super::link::Sender;
use crate::texture::Gpu;

/// The newest one, one SongPlayer reads, one to write, one to spare.
const COUNT: usize = 4;
/// After a fault everything is made anew, but not for every picture.
const AGAIN: Duration = Duration::from_secs(1);

/// A picture as CEF gives it.
pub enum Source<'a> {
    /// CEF's shared texture.
    Texture(*mut c_void),
    /// BGRA rows without gaps.
    Memory {
        bytes: &'a [u8],
        width: u32,
        height: u32,
    },
}

struct Slot {
    texture: ID3D11Texture2D,
    lock: IDXGIKeyedMutex,
    handle: Owned,
}

struct Set {
    id: u64,
    desc: D3D11_TEXTURE2D_DESC,
    slots: Vec<Slot>,
    order: Slots,
}

#[derive(Default)]
struct Ring {
    set: Option<Set>,
    /// SongPlayer may still be opening these.
    _old: Option<Set>,
    /// An open drop-down list: where it is, and its picture.
    list_at: Option<(i32, i32)>,
    list: Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)>,
}

#[derive(Default)]
struct Drawing {
    gpu: Option<Gpu>,
    rings: HashMap<Page, Ring>,
    /// No picture before this, after a fault.
    again: Option<Instant>,
}

thread_local! {
    static DRAWING: RefCell<Drawing> = RefCell::default();
}

/// Counted over all pages, and over a GPU that was lost.
static SETS: AtomicU64 = AtomicU64::new(1);

/// The page is gone.
pub fn close(page: Page) {
    DRAWING.with_borrow_mut(|d| d.rings.remove(&page));
}

/// Let the GPU go, on its thread and before that thread ends.
pub fn end() {
    DRAWING.take();
}

/// Where the page's drop-down list is now; `None`: it is closed.
pub fn list_at(page: Page, at: Option<(i32, i32)>) {
    DRAWING.with_borrow_mut(|d| {
        let ring = d.rings.entry(page).or_default();
        ring.list_at = at;
        if at.is_none() {
            ring.list = None;
        }
    });
}

/// Keep the picture of the page's drop-down list.
pub fn list(page: Page, source: &Source, out: &Sender) -> bool {
    let kept = draw(source, out, |gpu, rings| {
        let (theirs, desc) = opened(gpu, source)?;
        let own = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: 0,
            CPUAccessFlags: 0,
            MiscFlags: 0,
            ..desc
        };
        let ours = gpu.texture(&own)?;
        // SAFETY: both are of this device, with the same size and format.
        unsafe { gpu.context.CopyResource(&ours, &theirs) };
        gpu.finish()?;
        rings.entry(page).or_default().list = Some((ours, own));
        Ok(())
    });
    kept.is_some()
}

/// Give SongPlayer the page's new picture; `false`: it holds every texture, so
/// this one is lost. A fault is no such loss.
pub fn picture(page: Page, source: &Source, at_100ns: i64, out: &Sender) -> bool {
    let events = draw(source, out, |gpu, rings| {
        let (theirs, desc) = opened(gpu, source)?;
        let ring = rings.entry(page).or_default();
        let textures = ring.fit(gpu, &desc)?;
        let picture = ring.write(gpu, &theirs, &desc)?;
        Ok((textures, picture))
    });
    let Some((textures, picture)) = events else {
        return true;
    };
    if let Some(textures) = textures {
        out.event(&Event::Textures { page, textures });
    }
    let given = picture.is_some();
    if let Some((set, slot)) = picture {
        let picture = Picture {
            set,
            slot,
            at_100ns,
        };
        out.picture(&Event::Picture { page, picture });
    }
    given
}

fn draw<T>(
    source: &Source,
    out: &Sender,
    work: impl FnOnce(&Gpu, &mut HashMap<Page, Ring>) -> Result<T, String>,
) -> Option<T> {
    let result = DRAWING.with_borrow_mut(|d| {
        if d.again.is_some_and(|again| Instant::now() < again) {
            return Ok(None);
        }
        let result = d.gpu(source).and_then(|()| {
            let gpu = d.gpu.as_ref().ok_or("there is no GPU")?;
            work(gpu, &mut d.rings).map(Some)
        });
        if result.is_err() {
            // The adapter may be lost: all of it is made anew.
            *d = Drawing {
                again: Some(Instant::now() + AGAIN),
                ..Drawing::default()
            };
        }
        result
    });
    result.unwrap_or_else(|e| {
        let text = format!("a page's picture: {e}");
        out.event(&Event::Problem { text });
        None
    })
}

impl Drawing {
    fn gpu(&mut self, source: &Source) -> Result<(), String> {
        if self.gpu.is_none() {
            self.gpu = Some(match source {
                Source::Texture(handle) => Gpu::for_texture(HANDLE(*handle))?,
                Source::Memory { .. } => Gpu::first(|_| Ok(()))?,
            });
        }
        Ok(())
    }
}

fn opened(gpu: &Gpu, source: &Source) -> Result<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC), String> {
    match source {
        Source::Texture(handle) => {
            let texture = gpu
                .open(HANDLE(*handle))
                .map_err(|e| format!("opening it: {e}"))?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: `desc` is a valid out-pointer.
            unsafe { texture.GetDesc(&mut desc) };
            pixels(desc.Format)?;
            Ok((texture, desc))
        }
        Source::Memory {
            bytes,
            width,
            height,
        } => {
            let desc = plain(*width, *height, DXGI_FORMAT_B8G8R8A8_UNORM);
            let texture = gpu.texture(&desc)?;
            // SAFETY: `bytes` has `height` rows of `width` pixels of 4 bytes
            // (`on_paint`), the size and format of the texture.
            unsafe {
                gpu.context.UpdateSubresource(
                    &texture,
                    0,
                    None,
                    bytes.as_ptr().cast(),
                    width * 4,
                    0,
                );
            }
            Ok((texture, desc))
        }
    }
}

fn plain(width: u32, height: u32, format: DXGI_FORMAT) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: 0,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    }
}

fn pixels(format: DXGI_FORMAT) -> Result<Pixels, String> {
    match format {
        DXGI_FORMAT_B8G8R8A8_UNORM => Ok(Pixels::Bgra8),
        DXGI_FORMAT_R8G8B8A8_UNORM => Ok(Pixels::Rgba8),
        other => Err(format!("the format {other:?} is not known")),
    }
}

fn same(a: &D3D11_TEXTURE2D_DESC, b: &D3D11_TEXTURE2D_DESC) -> bool {
    (a.Width, a.Height, a.Format) == (b.Width, b.Height, b.Format)
}

impl Ring {
    /// Make the textures when the picture's size or format is new.
    fn fit(&mut self, gpu: &Gpu, desc: &D3D11_TEXTURE2D_DESC) -> Result<Option<Textures>, String> {
        if self.set.as_ref().is_some_and(|s| same(&s.desc, desc)) {
            return Ok(None);
        }
        let set = Set::new(gpu, desc)?;
        let textures = Textures {
            set: set.id,
            width: desc.Width,
            height: desc.Height,
            pixels: pixels(desc.Format)?,
            adapter: gpu.luid,
            handles: set.slots.iter().map(|s| s.handle.0.0 as u64).collect(),
        };
        self._old = self.set.replace(set);
        Ok(Some(textures))
    }

    /// Copy the picture into a free texture: `(set, slot)`. `None` when
    /// SongPlayer holds them all.
    fn write(
        &mut self,
        gpu: &Gpu,
        theirs: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
    ) -> Result<Option<(u64, usize)>, String> {
        let list = self.list.as_ref().zip(self.list_at);
        let Some(set) = &mut self.set else {
            return Ok(None);
        };
        for i in set.order.to_write() {
            let slot = &set.slots[i];
            if !slot.take()? {
                continue;
            }
            // SAFETY: both are of this device, with the same size and format.
            unsafe { gpu.context.CopyResource(&slot.texture, theirs) };
            if let Some(((picture, of), at)) = list
                && of.Format == desc.Format
            {
                draw_list(gpu, &slot.texture, desc, picture, of, at);
            }
            let ended = gpu.finish();
            slot.give()?;
            ended?;
            set.order.written(i);
            return Ok(Some((set.id, i)));
        }
        Ok(None)
    }
}

fn draw_list(
    gpu: &Gpu,
    page: &ID3D11Texture2D,
    page_desc: &D3D11_TEXTURE2D_DESC,
    list: &ID3D11Texture2D,
    desc: &D3D11_TEXTURE2D_DESC,
    at: (i32, i32),
) {
    let size = |d: &D3D11_TEXTURE2D_DESC| (d.Width, d.Height);
    let Some(part) = on_page(size(page_desc), size(desc), at) else {
        return;
    };
    let from = D3D11_BOX {
        left: part.from.0,
        top: part.from.1,
        front: 0,
        right: part.from.0 + part.size.0,
        bottom: part.from.1 + part.size.1,
        back: 1,
    };
    // SAFETY: the part lies inside both textures (`on_page`), which are of
    // this device and of one format.
    unsafe {
        gpu.context
            .CopySubresourceRegion(page, 0, part.to.0, part.to.1, 0, list, 0, Some(&from));
    }
}

impl Set {
    fn new(gpu: &Gpu, desc: &D3D11_TEXTURE2D_DESC) -> Result<Self, String> {
        let shared = D3D11_TEXTURE2D_DESC {
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0
                | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0) as u32,
            ..plain(desc.Width, desc.Height, desc.Format)
        };
        let slots = (0..COUNT).map(|_| Slot::new(gpu, &shared));
        Ok(Self {
            id: SETS.fetch_add(1, Ordering::Relaxed),
            desc: shared,
            slots: slots.collect::<Result<_, _>>()?,
            order: Slots::new(COUNT),
        })
    }
}

impl Slot {
    fn new(gpu: &Gpu, desc: &D3D11_TEXTURE2D_DESC) -> Result<Self, String> {
        let fail = |e: windows::core::Error| format!("a shared texture: {e}");
        let texture = gpu.texture(desc)?;
        let resource: IDXGIResource1 = texture.cast().map_err(fail)?;
        let access = (DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE).0;
        // SAFETY: no attributes (no child inherits it) and no name (nobody
        // else can open it); the new handle is owned at once.
        let handle = unsafe { resource.CreateSharedHandle(None, access, PCWSTR::null()) };
        Ok(Self {
            lock: texture.cast().map_err(fail)?,
            texture,
            handle: Owned(handle.map_err(fail)?),
        })
    }

    /// Take the texture if nobody has it now.
    fn take(&self) -> Result<bool, String> {
        // SAFETY: a plain call on a live object. The raw result is needed:
        // "somebody has it" is a success code for the `windows` crate.
        let result =
            unsafe { (Interface::vtable(&self.lock).AcquireSync)(self.lock.as_raw(), 0, 0) };
        match result.0 {
            0 => Ok(true),
            timeout if timeout == WAIT_TIMEOUT.0 as i32 => Ok(false),
            _ => Err(format!("taking a shared texture: {result:?}")),
        }
    }

    fn give(&self) -> Result<(), String> {
        // SAFETY: `take` took it.
        unsafe { self.lock.ReleaseSync(0) }.map_err(|e| format!("giving a shared texture: {e}"))
    }
}
