//! #388: NDI `SP-program`'s picture is UYVA, its bars transparent (the
//! owner's ROZHODNUTÉ 15.12.2026 on #388: the letterbox / pillarbox bars
//! arrive transparent in Spout AND in NDI, always). Pure.
//!
//! **The wire format** (NDI SDK, "Frame types": `NDIlib_FourCC_type_UYVA`,
//! 4:2:2:4): the UYVY plane, `height` rows of `width · 2` bytes (`U Y0 V
//! Y1` per pixel pair), then right after it the alpha plane, `height` rows
//! of `width` bytes (`stride / 2`), one byte a pixel, full range, NOT
//! premultiplied: [`uyva_len`] = `width · height · 3` bytes.
//!
//! **The alpha is coverage** ([`Cover`]), the rule `SP-program-MAX`'s and
//! the FHD Spout target's compositor follows (`Composition::clear_alpha`):
//! a pixel's alpha is the weight of the composition's BLACK (opaque: the
//! standby, Blank, a fade's missing side) plus the weight of every picture
//! that covers it. A picture's bars are transparent, a picture opaque, a
//! pixel both sides of a fade cover opaque, one only one side covers that
//! side's weight. `alpha8` = round(α_q8 · 255 / 256). #388 review: a side
//! faded over black on its own (a presentation item's fade, its bytes
//! darkened on the producer) is that much black over the whole canvas
//! ([`Cover::faded`]), its bars included.
//!
//! **The colour is straight.** The canvas picture (`program_canvas.rs`, the
//! fused kernel) is the premultiplied composite: each side at its weight
//! over the black. NDI's alpha is not premultiplied, and it tells a receiver
//! that cannot use alpha to "multiply the image against black". So where
//! 0 < α < 1 — a pixel only one side of a fade covers — the colour is
//! divided by α around its black: Y′ = 16 + (Y′ − 16) / α, C = 128 +
//! (C − 128) / α, rounded and saturated. At α = 1 (the picture, the black)
//! the bytes are the canvas's; at α = 0 (a bar) they are the black, Y 16 /
//! C 128, whatever was painted (review item 8, camera-box: a receiver that
//! drops the alpha shows black bars).
//!
//! **The conversion** ([`nv12_to_uyva_into`]): each UYVY row takes its luma
//! row and the NV12 chroma row `y / 2` (4:2:0 → 4:2:2, the chroma row
//! repeated), a pair's chroma divided by its left pixel's α (a placement's
//! offsets and sizes are even, so a pair never straddles an edge). It runs
//! in the sender's row bands ([`BandPool`]): band `i` converts rows
//! `h · i / K .. h · (i + 1) / K` of both planes.

use std::cell::RefCell;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::playback::band_pool::BandPool;
use crate::playback::program_transition::{Layout, Q8_ONE};

/// The bytes of a `width`×`height` UYVA picture: the UYVY plane (two a
/// pixel), then the alpha plane (one a pixel).
pub fn uyva_len(width: u32, height: u32) -> usize {
    width as usize * height as usize * 3
}

/// A part of the canvas a picture covers, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: u32,
    pub y0: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    /// The whole `width`×`height` canvas.
    pub fn whole(width: u32, height: u32) -> Self {
        Self {
            x0: 0,
            y0: 0,
            w: width,
            h: height,
        }
    }

    /// The columns `[a, b)` of row `y` inside it, `None` for a row it does
    /// not reach.
    fn columns(&self, y: u32) -> Option<(usize, usize)> {
        let inside = y >= self.y0 && y - self.y0 < self.h;
        inside.then(|| (self.x0 as usize, (self.x0 + self.w) as usize))
    }
}

/// What a canvas picture's alpha is made of: the Q8 weight of its black and
/// each picture side's place with its Q8 weight (#388).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cover {
    pub black_q8: u32,
    pub sides: [Option<(Rect, u32)>; 2],
}

impl Cover {
    /// Opaque everywhere: the standby black, a picture that fills the
    /// canvas.
    pub fn opaque() -> Self {
        Self {
            black_q8: Q8_ONE,
            sides: [None, None],
        }
    }

    /// #388 review: this cover with each side's own fade over black:
    /// `gains` (Q8, in the order of `sides`) of the pictures painted, whose
    /// bytes were faded on the producer (a presentation item's fade). Of a
    /// side's weight q only q·g/256 (rounded) covers its rectangle; the
    /// rest is black over the WHOLE canvas, the bars too (the compositor's
    /// rule, `Composition::clear_alpha`): a faded photo's bars fade in
    /// opaque black with it, where it covers it stays opaque. A gain of
    /// 256 changes nothing.
    pub fn faded(mut self, gains: [u32; 2]) -> Self {
        for (side, gain) in self.sides.iter_mut().zip(gains) {
            if let Some((_, q8)) = side {
                let covered = (*q8 * gain.min(Q8_ONE) + Q8_ONE / 2) / Q8_ONE;
                self.black_q8 += *q8 - covered;
                *q8 = covered;
            }
        }
        self
    }

    /// The Q8 alpha at (`x`, `y`): the black's weight plus each covering
    /// side's, at most [`Q8_ONE`].
    pub fn alpha_q8(&self, x: u32, y: u32) -> u32 {
        let covering = self
            .sides
            .iter()
            .flatten()
            .filter(|(rect, _)| {
                rect.columns(y)
                    .is_some_and(|(a, b)| (a..b).contains(&(x as usize)))
            })
            .map(|(_, q8)| *q8);
        (self.black_q8 + covering.sum::<u32>()).min(Q8_ONE)
    }

    /// Row `y`'s Q8 alpha of each of its `out.len()` pixels, into `out`.
    fn row(&self, y: u32, out: &mut [u32]) {
        out.fill(self.black_q8);
        for (rect, q8) in self.sides.iter().flatten() {
            if let Some((a, b)) = rect.columns(y) {
                let end = b.min(out.len());
                for alpha in &mut out[a.min(end)..end] {
                    *alpha += q8;
                }
            }
        }
        for alpha in out {
            *alpha = (*alpha).min(Q8_ONE);
        }
    }
}

/// A Q8 alpha as the wire's full-range byte: round(α · 255 / 256).
pub fn alpha8(q8: u32) -> u8 {
    ((q8.min(Q8_ONE) * 255 + Q8_ONE / 2) / Q8_ONE) as u8
}

/// A premultiplied limited-range `code` made straight at Q8 alpha
/// `alpha_q8`: `centre + (code − centre) / α` (the black's own value is
/// `centre`: Y 16, C 128), rounded half up and saturated; the code itself
/// at α 1; at α 0 the black (`centre`) whatever was painted (review item 8:
/// a receiver that drops the alpha shows black bars).
pub fn straight(code: u8, centre: u8, alpha_q8: u32) -> u8 {
    if alpha_q8 == 0 {
        return centre;
    }
    if alpha_q8 >= Q8_ONE {
        return code;
    }
    let alpha = alpha_q8 as i32;
    let scaled = (i32::from(code) - i32::from(centre)) * Q8_ONE as i32;
    let quotient = (2 * scaled + alpha).div_euclid(2 * alpha);
    (i32::from(centre) + quotient).clamp(0, 255) as u8
}

/// The NV12 bytes one band reads: the luma and chroma planes, or nothing
/// when the picture is not whole NV12 for the canvas (then it is black).
#[derive(Clone, Copy)]
struct Planes<'a> {
    stride: usize,
    luma: &'a [u8],
    chroma: &'a [u8],
}

impl<'a> Planes<'a> {
    fn of(canvas: Layout, nv12: &'a [u8]) -> Option<Self> {
        let (stride, h) = (canvas.stride as usize, canvas.height as usize);
        let luma = stride * h;
        let chroma = stride * h.div_ceil(2);
        let whole = stride >= canvas.width as usize + canvas.width as usize % 2;
        (whole && nv12.len() >= luma + chroma).then(|| Self {
            stride,
            luma: &nv12[..luma],
            chroma: &nv12[luma..luma + chroma],
        })
    }
}

/// The most row bands one conversion is cut into: the sender's pool has at
/// most `MAX_MIX_BANDS` (6); a larger pool converts in this many, its other
/// bands idle. The band list is an array of this size: no allocation per
/// boundary.
const MAX_UYVA_BANDS: usize = 16;

/// One band's rows: the first, and its parts of both planes, not yet
/// written (the conversion writes every byte of them).
struct Band<'o> {
    first: usize,
    uyvy: &'o mut [MaybeUninit<u8>],
    alpha: &'o mut [MaybeUninit<u8>],
}

thread_local! {
    /// A row's Q8 alphas, kept by each thread that converts (the sender's
    /// own and its pool's persistent workers): no allocation per boundary.
    static ROW_ALPHAS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

/// Convert the `canvas` NV12 picture `nv12` (the premultiplied composite)
/// into UYVA appended to `out` ([`uyva_len`] bytes), its alpha by `cover`,
/// its colour made straight where 0 < α < 1, in the `pool`'s row bands. A
/// picture that is not whole NV12 for the canvas converts as the black.
/// An odd last column (never the 1920 canvas) is the black.
///
/// #388 review: the bands write `out`'s spare capacity directly (no 6 MB
/// memset first, which they overwrote anyway); the length grows only once
/// every band wrote every byte of its rows.
pub fn nv12_to_uyva_into(
    canvas: Layout,
    nv12: &[u8],
    cover: &Cover,
    pool: &BandPool,
    out: &mut Vec<u8>,
) {
    let (w, h) = (canvas.width as usize, canvas.height as usize);
    let total = uyva_len(canvas.width, canvas.height);
    let base = out.len();
    out.reserve(total);
    let (mut uyvy, mut alpha) = out.spare_capacity_mut()[..total].split_at_mut(2 * w * h);
    let k = pool.bands().clamp(1, MAX_UYVA_BANDS);
    let mut bands: [Mutex<Option<Band<'_>>>; MAX_UYVA_BANDS] =
        std::array::from_fn(|_| Mutex::new(None));
    for (i, slot) in bands.iter_mut().enumerate().take(k) {
        let (first, last) = (h * i / k, h * (i + 1) / k);
        let rows = last - first;
        let (band_uyvy, rest) = std::mem::take(&mut uyvy).split_at_mut(2 * w * rows);
        uyvy = rest;
        let (band_alpha, rest) = std::mem::take(&mut alpha).split_at_mut(w * rows);
        alpha = rest;
        *slot.get_mut().unwrap_or_else(PoisonError::into_inner) = Some(Band {
            first,
            uyvy: band_uyvy,
            alpha: band_alpha,
        });
    }
    let planes = Planes::of(canvas, nv12);
    let converted = AtomicUsize::new(0);
    pool.run(&|band: usize| {
        let taken = bands
            .get(band)
            .and_then(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner).take());
        if let Some(band) = taken {
            convert_band(band, w, planes, cover);
            converted.fetch_add(1, Ordering::Relaxed);
        }
    });
    assert_eq!(
        converted.into_inner(),
        k,
        "every band of the UYVA picture converted"
    );
    // SAFETY: the `k` bands' slices split `out`'s first `total` spare bytes
    // between them, every one in exactly one band, and each band was
    // converted (counted above; `pool.run` returns only once every band is
    // done, and panics instead when one panicked), which writes every byte
    // of its slices (`convert_band`).
    unsafe { out.set_len(base + total) };
}

/// Write `bytes` into `out`, element by element (as many as both hold).
fn put(out: &mut [MaybeUninit<u8>], bytes: &[u8]) {
    for (slot, byte) in out.iter_mut().zip(bytes) {
        slot.write(*byte);
    }
}

/// Convert one band's rows: every byte of its slices written.
fn convert_band(band: Band<'_>, w: usize, planes: Option<Planes<'_>>, cover: &Cover) {
    ROW_ALPHAS.with_borrow_mut(|alphas| {
        alphas.resize(w, 0);
        let rows = band
            .uyvy
            .chunks_mut(2 * w.max(1))
            .zip(band.alpha.chunks_mut(w.max(1)));
        for (i, (uyvy, alpha)) in rows.enumerate() {
            let y = band.first + i;
            cover.row(y as u32, alphas);
            for (out, q8) in alpha.iter_mut().zip(alphas.iter()) {
                out.write(alpha8(*q8));
            }
            let Some(planes) = planes else {
                black_row(uyvy);
                continue;
            };
            let luma = &planes.luma[y * planes.stride..][..w];
            let chroma = &planes.chroma[y / 2 * planes.stride..];
            for (pair, out) in uyvy.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (left, right) = (2 * pair, 2 * pair + 1);
                let (a0, a1) = (alphas[left], alphas[right]);
                put(
                    out,
                    &[
                        straight(chroma[2 * pair], 128, a0),
                        straight(luma[left], 16, a0),
                        straight(chroma[2 * pair + 1], 128, a0),
                        straight(luma[right], 16, a1),
                    ],
                );
            }
            if w % 2 == 1 {
                put(&mut uyvy[2 * w - 2..], &[128, 16]);
            }
        }
    });
}

/// The tests' shorthand: `nv12` (a `canvas` picture) as the UYVA NDI gets
/// for it, covered by `cover`, in one band.
#[cfg(test)]
pub(crate) fn uyva_of(canvas: Layout, nv12: &[u8], cover: &Cover) -> Vec<u8> {
    let pool = BandPool::new("uyva-of", 1);
    let mut out = Vec::new();
    nv12_to_uyva_into(canvas, nv12, cover, &pool, &mut out);
    out
}

/// The tests' inverse of an opaque conversion: the NV12 picture (stride
/// `width`) whose UYVA is `uyva` — each luma from its UYVY byte, each chroma
/// pair from its even row (a UYVY row repeats its NV12 chroma row). Exact
/// where alpha is 0 or 1.
#[cfg(test)]
pub(crate) fn nv12_of_uyva(uyva: &[u8], width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let uyvy = &uyva[..2 * w * h];
    let mut nv12: Vec<u8> = uyvy.iter().skip(1).step_by(2).copied().collect();
    for row in uyvy.chunks(2 * w).step_by(2) {
        for pair in row.chunks(4) {
            nv12.extend([pair[0], pair[2]]);
        }
    }
    nv12
}

/// The tests' view of a UYVA picture's alpha plane.
#[cfg(test)]
pub(crate) fn alpha_of(uyva: &[u8], width: u32, height: u32) -> &[u8] {
    &uyva[2 * width as usize * height as usize..]
}

/// A row of UYVY black: every byte written.
fn black_row(uyvy: &mut [MaybeUninit<u8>]) {
    for (i, byte) in uyvy.iter_mut().enumerate() {
        byte.write(if i % 2 == 0 { 128 } else { 16 });
    }
}

#[cfg(test)]
#[path = "program_uyva_tests.rs"]
mod tests;
