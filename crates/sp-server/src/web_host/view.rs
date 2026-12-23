//! A page's picture for the operator's browser (#415): read, made smaller and
//! packed as a JPEG on a thread of its own, one at a time.
//!
//! - Only the packing goes to the background: SongPlayer's class is HIGH, where
//!   the lowest thread priority still stands above Arena. The reading never:
//!   a thread put aside while it holds the page's texture would stop the page.
//!   Nor do its buffers grow there ([`Room`]): it could hold the heap's lock.
//! - All views share one thread, one graphics device and the packed pictures
//!   ([`WebHost::eyes`]): only one page is in the hand, however many look.

use std::sync::{Arc, Weak, mpsc};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use jpeg_encoder::{ColorType, Encoder};
use tokio::sync::oneshot;
use tracing::warn;

use super::WebHost;
use super::feed::{Feed, Shown};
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

/// Which picture it is: its page's feed, the number and the time. A page
/// loaded anew counts from zero again.
pub type Which = (usize, u64, i64);

/// The newest picture of `feed`, and which one it is.
pub fn newest(feed: &Arc<Feed>) -> Option<(Which, Shown)> {
    let pictures = feed.counts().pictures;
    let shown = feed.shown()?;
    let which = (Arc::as_ptr(feed) as usize, pictures, shown.at_100ns);
    Some((which, shown))
}

/// A packed picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packed {
    pub which: Which,
    pub jpeg: Bytes,
}

type Asked = (Which, Shown, Quality, oneshot::Sender<Option<Packed>>);

/// Whether the picture `packed` so long ago is the answer for `asked`: it is
/// that one, or a new one is not due yet.
fn is_answer(packed: Which, age: Duration, asked: Which, quality: Quality) -> bool {
    let due = Duration::from_secs(1) / quality.per_second * 3 / 4;
    packed == asked || (packed.0 == asked.0 && age < due)
}

/// The thread; it ends when this is dropped.
pub struct Eyes(mpsc::Sender<Asked>);

impl Eyes {
    /// `reader` is made on the thread, which owns its graphics device.
    pub fn open(reader: fn() -> Box<dyn ReadPage>) -> Self {
        let (tx, rx) = mpsc::channel::<Asked>();
        let started = std::thread::Builder::new()
            .name("web-page-view".into())
            .spawn(move || {
                let mut reader = reader();
                // Used again for each picture.
                let (mut picture, mut room) = (Nv12::default(), Room::default());
                // The last one of each quality.
                let mut packed: Vec<(Quality, Instant, Packed)> = Vec::new();
                for (which, shown, quality, answer) in rx {
                    let now = Instant::now();
                    let last = packed.iter().find(|p| p.0 == quality);
                    let known = last.filter(|(_, at, p)| {
                        is_answer(p.which, now.duration_since(*at), which, quality)
                    });
                    if let Some((.., known)) = known {
                        let _ = answer.send(Some(known.clone()));
                        continue;
                    }
                    let got = reader.read(&shown, &mut picture);
                    let new = got && {
                        room.make(&picture, quality.max_width);
                        in_background(|| jpeg(&picture, quality, &mut room))
                    };
                    let new = new.then(|| Packed {
                        which,
                        jpeg: Bytes::copy_from_slice(&room.jpeg),
                    });
                    if let Some(new) = &new {
                        packed.retain(|p| p.0 != quality);
                        packed.push((quality, now, new.clone()));
                    }
                    let _ = answer.send(new);
                }
            });
        if let Err(e) = started {
            warn!(%e, "web page: the thread of the operator's view did not start");
        }
        Self(tx)
    }

    /// The picture as a JPEG, or the one before it when a new one is not due
    /// yet; `None` when it cannot be had now.
    pub async fn look(&self, which: Which, shown: Shown, quality: Quality) -> Option<Packed> {
        let (tx, rx) = oneshot::channel();
        self.0.send((which, shown, quality, tx)).ok()?;
        rx.await.ok().flatten()
    }
}

impl WebHost {
    /// The one thread of all open views; it ends with the last of them.
    pub fn eyes(&self, reader: fn() -> Box<dyn ReadPage>) -> Arc<Eyes> {
        let mut shared: std::sync::MutexGuard<'_, Weak<Eyes>> = self.views();
        shared.upgrade().unwrap_or_else(|| {
            let eyes = Arc::new(Eyes::open(reader));
            *shared = Arc::downgrade(&eyes);
            eyes
        })
    }
}

#[cfg(windows)]
#[cfg_attr(test, mutants::skip)] // Windows thread calls
fn in_background<T>(work: impl FnOnce() -> T) -> T {
    sp_web::win::in_background(work, |e| {
        warn!(e, "web page: packing it for the browser");
    })
}

#[cfg(not(windows))]
fn in_background<T>(work: impl FnOnce() -> T) -> T {
    work()
}

/// What the packing writes to, used again for each picture.
#[derive(Default)]
struct Room {
    columns: Vec<(usize, usize, i32)>,
    rgb: Vec<u8>,
    jpeg: Vec<u8>,
}

impl Room {
    /// Room for `picture` made smaller. The JPEG takes far less than the points.
    fn make(&mut self, picture: &Nv12, max_width: u32) {
        let (w, h) = small_size(picture, max_width);
        self.columns.clear();
        self.columns.reserve(w);
        for bytes in [&mut self.rgb, &mut self.jpeg] {
            bytes.clear();
            bytes.reserve(w * h * 3);
        }
    }
}

/// Pack the picture into `room.jpeg`; `false` when it cannot be.
fn jpeg(picture: &Nv12, quality: Quality, room: &mut Room) -> bool {
    let Some((width, height)) = small(picture, quality.max_width, room) else {
        return false;
    };
    room.jpeg.clear();
    let encoder = Encoder::new(&mut room.jpeg, quality.jpeg);
    let done = encoder.encode(&room.rgb, width, height, ColorType::Rgb);
    if let Err(e) = &done {
        warn!(%e, "web page: its picture could not be packed");
    }
    done.is_ok()
}

/// The size of the picture at most `max_width` wide; nothing for no picture.
fn small_size(picture: &Nv12, max_width: u32) -> (usize, usize) {
    let (w, h) = (picture.width as usize, picture.height as usize);
    if w == 0 || h == 0 || max_width == 0 {
        return (0, 0);
    }
    let out_w = w.min(max_width as usize);
    (out_w, ((h * out_w + w / 2) / w).max(1))
}

/// For one row or column of the smaller picture: the two source lines it lies
/// between and the share of the second, of 256.
fn between(at: usize, of: usize, source: usize) -> (usize, usize, i32) {
    // In 256ths of a source line, from the middle of the first one.
    // Below the last one's end, as `at` is below `of`.
    let place = ((2 * at + 1) * source * 256 / (2 * of)).saturating_sub(128);
    let first = place / 256;
    (first, (first + 1).min(source - 1), (place % 256) as i32)
}

/// The picture as RGB into `room.rgb`, at most `max_width` wide: smoothed, so
/// that small letters stay readable. Its size.
fn small(picture: &Nv12, max_width: u32, room: &mut Room) -> Option<(u16, u16)> {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let (out_w, out_h) = small_size(picture, max_width);
    if out_w == 0 || picture.bytes.len() < w * h * 3 / 2 {
        return None;
    }
    let (luma, chroma) = picture.bytes.split_at(w * h);
    let Room { columns, rgb, .. } = room;
    columns.clear();
    columns.extend((0..out_w).map(|x| between(x, out_w, w)));
    rgb.clear();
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
    Some((out_w as u16, out_h as u16))
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
