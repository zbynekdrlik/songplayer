//! A page's newest picture as NV12 (#415): read off the host's shared textures
//! by the reader of the thread that needs it (the program's producer, the
//! operator's view). Off Windows there is none.

use super::feed::Shown;

/// A page's picture: NV12, its rows packed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nv12 {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

pub trait ReadPage {
    /// `None`: not this time (the host holds the texture, or the graphics card
    /// failed; the reader starts anew by itself).
    fn read(&mut self, shown: &Shown) -> Option<Nv12>;
}

#[cfg(windows)]
pub use win::Reader;

#[cfg(windows)]
mod win {
    use std::os::windows::io::AsRawHandle;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use sp_gpu::{GpuError, PageReader};
    use tracing::warn;

    use super::{Nv12, ReadPage, Shown};
    use crate::web_host::feed::TextureSet;

    /// After a failure the next try waits this long.
    const RETRY: Duration = Duration::from_secs(1);

    /// Reads on one graphics device of its own.
    #[derive(Default)]
    pub struct Reader {
        open: Option<Open>,
        /// The set that could not be read, and when to try it again.
        failed: Option<(Arc<TextureSet>, Instant)>,
    }

    struct Open {
        gpu: PageReader,
        size: (u32, u32),
        /// Kept: the handles stay open as long as the textures are used.
        of: Arc<TextureSet>,
    }

    impl Reader {
        fn try_read(&mut self, shown: &Shown) -> Result<Option<Nv12>, GpuError> {
            let of = &shown.textures;
            if self.open.as_ref().is_none_or(|o| !Arc::ptr_eq(&o.of, of)) {
                // The device stays while the pages are on the same card.
                let same = self.open.take().filter(|o| o.of.adapter == of.adapter);
                let mut gpu = match same {
                    Some(open) => open.gpu,
                    None => PageReader::new(of.adapter)?,
                };
                let handles: Vec<_> = of.textures.iter().map(|t| t.as_raw_handle()).collect();
                let size = gpu.open(&handles)?;
                self.open = Some(Open {
                    gpu,
                    size,
                    of: of.clone(),
                });
            }
            let Some(open) = &self.open else {
                return Ok(None);
            };
            let (width, height) = open.size;
            let len = width as usize * height as usize * 3 / 2;
            let mut bytes = sp_decoder::frame_pool::take(len);
            let got = open.gpu.read(shown.slot, &mut bytes)?;
            Ok(got.then_some(Nv12 {
                width,
                height,
                bytes,
            }))
        }
    }

    impl ReadPage for Reader {
        fn read(&mut self, shown: &Shown) -> Option<Nv12> {
            if let Some((set, until)) = &self.failed
                && Arc::ptr_eq(set, &shown.textures)
                && Instant::now() < *until
            {
                return None;
            }
            self.failed = None;
            match self.try_read(shown) {
                Ok(picture) => picture,
                Err(e) => {
                    warn!(%e, "web page: its picture could not be read - the last one stays");
                    self.open = None;
                    self.failed = Some((shown.textures.clone(), Instant::now() + RETRY));
                    None
                }
            }
        }
    }
}
