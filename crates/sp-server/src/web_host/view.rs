//! A page's picture for the operator's browser (#415): read, made smaller and
//! packed as a JPEG on a thread of its own, one at a time and below the
//! threads that play.

use std::sync::mpsc;

use jpeg_encoder::{ColorType, Encoder};
use tokio::sync::oneshot;
use tracing::warn;

use super::feed::Shown;
use super::picture::{Nv12, ReadPage};

/// What a connection can carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quality {
    pub max_width: u32,
    pub per_second: u32,
    /// Of the JPEG, 1 to 100.
    pub jpeg: u8,
}

/// In the hall.
pub const LAN: Quality = Quality {
    max_width: 1_280,
    per_second: 30,
    jpeg: 75,
};
/// Through Cloudflare.
pub const TUNNEL: Quality = Quality {
    max_width: 960,
    per_second: 10,
    jpeg: 60,
};

type Asked = (Shown, Quality, oneshot::Sender<Option<Vec<u8>>>);

/// The thread; it ends when this is dropped.
pub struct Eyes(mpsc::Sender<Asked>);

impl Eyes {
    /// `reader` is made on the thread, which owns its graphics device.
    pub fn open(reader: fn() -> Box<dyn ReadPage>) -> Self {
        let (tx, rx) = mpsc::channel::<Asked>();
        let started = std::thread::Builder::new()
            .name("web-page-view".into())
            .spawn(move || {
                #[cfg(windows)]
                lower_priority();
                let mut reader = reader();
                for (shown, quality, answer) in rx {
                    let picture = reader.read(&shown);
                    let _ = answer.send(picture.and_then(|p| jpeg(&p, quality)));
                }
            });
        if let Err(e) = started {
            warn!(%e, "web page: the thread of the operator's view did not start");
        }
        Self(tx)
    }

    /// The picture as a JPEG; `None` when it cannot be had now.
    pub async fn look(&self, shown: Shown, quality: Quality) -> Option<Vec<u8>> {
        let (tx, rx) = oneshot::channel();
        self.0.send((shown, quality, tx)).ok()?;
        rx.await.ok().flatten()
    }
}

/// SongPlayer's class is HIGH: a normal thread of it would stand above
/// Arena's.
#[cfg(windows)]
#[cfg_attr(test, mutants::skip)] // a Windows thread call
fn lower_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
    };
    // SAFETY: a leaf call on the calling thread's own pseudo-handle.
    if unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) } == 0 {
        warn!("web page: the view's thread could not be put below the others");
    }
}

fn jpeg(picture: &Nv12, quality: Quality) -> Option<Vec<u8>> {
    let (width, height, rgb) = small(picture, quality.max_width)?;
    let mut out = Vec::new();
    let encoder = Encoder::new(&mut out, quality.jpeg);
    match encoder.encode(&rgb, width, height, ColorType::Rgb) {
        Ok(()) => Some(out),
        Err(e) => {
            warn!(%e, "web page: its picture could not be packed");
            None
        }
    }
}

/// For one row or column of the smaller picture: the two source lines it lies
/// between and the share of the second, of 256.
fn between(at: usize, of: usize, source: usize) -> (usize, usize, i32) {
    // In 256ths of a source line, from the middle of the first one.
    let place = ((2 * at + 1) * source * 256 / (2 * of)).saturating_sub(128);
    let first = (place / 256).min(source - 1);
    (first, (first + 1).min(source - 1), (place % 256) as i32)
}

/// The picture as RGB, at most `max_width` wide: smoothed, so that small
/// letters stay readable.
fn small(picture: &Nv12, max_width: u32) -> Option<(u16, u16, Vec<u8>)> {
    let (w, h) = (picture.width as usize, picture.height as usize);
    if w == 0 || h == 0 || max_width == 0 || picture.bytes.len() < w * h * 3 / 2 {
        return None;
    }
    let out_w = w.min(max_width as usize);
    let out_h = ((h * out_w + w / 2) / w).max(1);
    let (luma, chroma) = picture.bytes.split_at(w * h);
    let columns: Vec<_> = (0..out_w).map(|x| between(x, out_w, w)).collect();
    let mut rgb = Vec::with_capacity(out_w * out_h * 3);
    for y in 0..out_h {
        let (above, below, down) = between(y, out_h, h);
        let (above, below) = (&luma[above * w..][..w], &luma[below * w..][..w]);
        let colours = &chroma[(y * h / out_h / 2).min(h / 2 - 1) * w..][..w];
        for (x, &(left, right, part)) in columns.iter().enumerate() {
            let mix =
                |row: &[u8]| i32::from(row[left]) * (256 - part) + i32::from(row[right]) * part;
            let y16 = (mix(above) * (256 - down) + mix(below) * down) >> 8;
            let c = (x * w / out_w) & !1;
            let (cb, cr) = (i32::from(colours[c]) - 128, i32::from(colours[c + 1]) - 128);
            // BT.709, limited range, in 65536ths.
            let light = (y16 - (16 << 8)) * 298;
            let out = |v: i32| ((v + 32_768) >> 16).clamp(0, 255) as u8;
            rgb.push(out(light + 117_489 * cr));
            rgb.push(out(light - 13_975 * cb - 34_925 * cr));
            rgb.push(out(light + 138_438 * cb));
        }
    }
    Some((out_w as u16, out_h as u16, rgb))
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
