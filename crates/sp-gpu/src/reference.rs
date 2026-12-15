//! The CPU model of what the compositor draws (pure): the expected BGRA of
//! one canvas pixel, for the WARP pixel pins (`tests/warp.rs`) and for any
//! later check of a GPU frame.
//!
//! The canvas is the compositor's own render target: each layer carries its
//! place in it (`Composition::layers_in`), so the one model serves
//! `SP-program-MAX`'s 3840×2160 and, #239, the `SP-program` sender's
//! 1920×1080 alike.
//!
//! It follows the GPU's own semantics step by step, not the CPU NV12 fit
//! (`sp-server`'s `nv12_mix`, which writes NV12 at the canvas's resolution):
//!
//! - **Coverage.** A quad covers the pixels whose centres lie inside its
//!   place (`Layer::place`, inside the target; its edges are on pixel edges,
//!   `quad::ndc_rect`).
//! - **Texture coordinates.** At pixel `x` the quad's u is
//!   `left + t·(right − left)` with `t = (x − x0 + ½) / w` (the rasterizer
//!   interpolates the corners' values at the pixel centre) and `left`,
//!   `right` the layer's `uv_rect` (#267: the part of the picture the quad
//!   shows, the same f32 values the shader gets; the whole picture
//!   `[0, 0, 1, 1]` gives exactly `t`), v alike.
//! - **Sampling.** Direct3D 11's bilinear filter on a texture of `size`
//!   texels: texel coordinate `u·size − ½`, the floor and the next texel
//!   weighted by the fraction, both clamped to the edge (CLAMP addressing).
//!   This is the pixel-centre rule of `program_transition::tap`. Luma is
//!   sampled on its own grid, the UV plane on its half-size grid, both at the
//!   same u, v, so chroma is interpolated at every output pixel.
//! - **Colour.** [`yuv_to_rgb`]: the f32 rows of
//!   [`BT709_LIMITED_TO_FULL`](crate::BT709_LIMITED_TO_FULL), saturated.
//! - **Blend.** The render target is cleared to black, then each layer is
//!   ADDED at its weight, in order, and stored in 8 bits between the draws:
//!   `c = unorm8(c/255 + rgb·w)`.
//! - **Alpha (#388).** The clear's alpha is the composition's
//!   (`Composition::clear_alpha`: the weight of its black), stored in 8
//!   bits; each layer that covers the pixel adds its alpha to it the same
//!   way, `a = unorm8(a/255 + α)` (`Layer::alpha`: its weight, times its
//!   picture's own fade gain). A bar no layer reaches keeps the clear's.
//!
//! **How far a correct GPU may be from this model: [`tolerance`], one code
//! per layer that covers the pixel.** What the GPU may do differently:
//!
//! - Direct3D 11 guarantees only 8 bits of sub-texel precision in the filter
//!   weights (this model's are exact). On the pins' smooth pictures (≤ 12
//!   luma codes per texel across, ≤ 5 down, ≤ 8 chroma codes per chroma
//!   texel) that moves a layer's colour by at most ~0.2 of a code (the
//!   largest row gain is B's 2.11 per chroma code);
//! - its float → UNORM rounding may differ from round-half-away by up to
//!   0.6 ULP, and it computes in f32.
//!
//! So each layer's value reaches the render target within δ < 1 code of
//! the model's, and each stored draw rounds once. If the stored value after
//! k − 1 layers is off by an integer n, |n| ≤ k − 1, the k-th store is
//! `round(m + n + δ) = n + round(m + δ)`, and `round(m + δ)` is within 1 of
//! `round(m)`: within k codes. The bars (no layer) are exactly the clear's
//! black, a plain picture is within 1 code, and a pixel both sides of a fade
//! cover is within 2 (review round 1: a simulation with 8-bit weights put 22
//! of the 50 % fade's pins 2 codes off). A sharp test picture (0 → 255
//! between texels) breaks the δ < 1 premise — keep the pins' pictures
//! smooth.
//!
//! #388: alpha follows the same argument: each layer's weight is exact in
//! f32 and its store rounds once, so it is within one code per covering
//! layer, plus one when the clear itself is a fraction (its float → UNORM
//! store may round a half code either way; 0 and 1 are exact):
//! [`alpha_tolerance`].

use crate::color::matrix_f32;
use crate::composition::Layer;
use crate::picture::Plane;

/// The expected BGRA at canvas pixel (`x`, `y`) once `layers` (a
/// composition's [`layers`](crate::Composition::layers)) are drawn over the
/// black canvas cleared to alpha `clear_alpha` (#388: the composition's
/// [`clear_alpha`](crate::Composition::clear_alpha)). Each layer that covers
/// the pixel adds its weighted colour and its alpha (`Layer::alpha`), stored in
/// 8 bits after each draw. #279 P2: a ring frame's layer, whose bytes the
/// model cannot read, adds neither.
pub fn pixel(layers: &[Layer<'_>], clear_alpha: f32, x: u32, y: u32) -> [u8; 4] {
    let mut rgb = [0u8; 3];
    let mut alpha = unorm8(f64::from(clear_alpha));
    for layer in layers {
        if let Some(sampled) = layer_rgb(layer, x, y) {
            let weight = f64::from(layer.weight);
            for (channel, value) in rgb.iter_mut().zip(sampled) {
                *channel = unorm8(f64::from(*channel) / 255.0 + value * weight);
            }
            alpha = unorm8(f64::from(alpha) / 255.0 + f64::from(layer.alpha));
        }
    }
    [rgb[2], rgb[1], rgb[0], alpha]
}

/// The saturated RGB `layer`'s quad draws at canvas pixel (`x`, `y`) before
/// its weight, or `None` when the quad does not cover the pixel (or the
/// picture is not whole NV12: the compositor refuses one before drawing).
/// #279 P2: the model reads the picture's bytes, so a layer of a ring frame
/// (`Side::Gpu`) reads `None` too: take the reference of the composition
/// of the CPU picture written into the slot.
pub fn layer_rgb(layer: &Layer<'_>, x: u32, y: u32) -> Option<[f64; 3]> {
    let (dx, dy) = offset_in(layer, x, y)?;
    let place = layer.place;
    let [left, top, right, bottom] = layer.uv_rect;
    let u = between(left, right, (f64::from(dx) + 0.5) / f64::from(place.w));
    let v = between(top, bottom, (f64::from(dy) + 0.5) / f64::from(place.h));
    let picture = layer.side.cpu()?;
    let planes = picture.planes().ok()?;
    let (data, pitch) = (picture.data, planes.pitch);
    let luma = sample(data, planes.luma, pitch, 1, 0, u, v);
    let cb = sample(data, planes.chroma, pitch, 2, 0, u, v);
    let cr = sample(data, planes.chroma, pitch, 2, 1, u, v);
    Some(yuv_to_rgb(luma, cb, cr))
}

/// The texture coordinate a fraction `t` of the way across a quad whose
/// edges carry `start` and `end` (#267: a side of its `uv_rect`): the
/// rasterizer's linear interpolation of the two corners, `start +
/// t·(end − start)`.
fn between(start: f32, end: f32, t: f64) -> f64 {
    let start = f64::from(start);
    start + t * (f64::from(end) - start)
}

/// Where canvas pixel (`x`, `y`) lies inside `layer`'s quad, or `None`
/// when the quad does not cover it.
fn offset_in(layer: &Layer<'_>, x: u32, y: u32) -> Option<(u32, u32)> {
    let place = layer.place;
    let dx = x.checked_sub(place.off_x)?;
    let dy = y.checked_sub(place.off_y)?;
    if dx >= place.w || dy >= place.h {
        return None;
    }
    Some((dx, dy))
}

/// Whether `layer`'s quad covers canvas pixel (`x`, `y`): the pixel's centre
/// is inside its place.
pub fn covers(layer: &Layer<'_>, x: u32, y: u32) -> bool {
    offset_in(layer, x, y).is_some()
}

/// How many codes per colour channel a correct GPU frame may differ from
/// [`pixel`] at (`x`, `y`): the number of `layers` that cover it (module
/// doc). 0 means exact (the bars, the black).
pub fn tolerance(layers: &[Layer<'_>], x: u32, y: u32) -> u8 {
    let covering = layers.iter().filter(|layer| covers(layer, x, y)).count();
    u8::try_from(covering).unwrap_or(u8::MAX)
}

/// #388: how many codes a correct GPU frame's alpha may differ from
/// [`pixel`]'s at (`x`, `y`) over a clear of `clear_alpha`: one per layer
/// that covers it ([`tolerance`]), plus one when the clear is a fraction
/// (module doc). A bar of a picture (clear 0) and the black (clear 1) are
/// exact.
pub fn alpha_tolerance(layers: &[Layer<'_>], clear_alpha: f32, x: u32, y: u32) -> u8 {
    let fraction = clear_alpha > 0.0 && clear_alpha < 1.0;
    tolerance(layers, x, y).saturating_add(u8::from(fraction))
}

/// Direct3D 11's bilinear sample of one channel of `plane` at normalized
/// (`u`, `v`), as UNORM (code / 255). A texel is `channels` bytes, the one
/// read is byte `channel` of it (the UV plane: 2 bytes, U then V).
pub fn sample(
    data: &[u8],
    plane: Plane,
    pitch: u32,
    channels: usize,
    channel: usize,
    u: f64,
    v: f64,
) -> f64 {
    let (x0, x1, fx) = taps(u, plane.width);
    let (y0, y1, fy) = taps(v, plane.height);
    let texel = |x: usize, y: usize| {
        let at = plane.offset + y * pitch as usize + x * channels + channel;
        f64::from(data[at]) / 255.0
    };
    let top = texel(x0, y0) * (1.0 - fx) + texel(x1, y0) * fx;
    let bottom = texel(x0, y1) * (1.0 - fx) + texel(x1, y1) * fx;
    top * (1.0 - fy) + bottom * fy
}

/// The two texels the bilinear filter reads along an axis of `size` texels
/// at normalized coordinate `u`, and the weight of the second: texel
/// coordinate `t = u·size − ½`, the texels ⌊t⌋ and ⌊t⌋ + 1 clamped to
/// `[0, size − 1]`, the weight `t − ⌊t⌋` (unclamped: past an edge both
/// texels are the edge texel, so the weight no longer matters).
pub fn taps(u: f64, size: u32) -> (usize, usize, f64) {
    let t = u * f64::from(size) - 0.5;
    let floor = t.floor();
    let last = f64::from(size.saturating_sub(1));
    let first = floor.clamp(0.0, last) as usize;
    let second = (floor + 1.0).clamp(0.0, last) as usize;
    (first, second, t - floor)
}

/// The shader's colour conversion of sampled UNORM `y`, `u`, `v`: each
/// channel the dot product of its f32 row with (y, u, v, 1), saturated to
/// [0, 1].
pub fn yuv_to_rgb(y: f64, u: f64, v: f64) -> [f64; 3] {
    matrix_f32().map(|row| {
        let [a, b, c, d] = row.map(f64::from);
        (a * y + b * u + c * v + d).clamp(0.0, 1.0)
    })
}

/// A value stored in an 8-bit UNORM render target: clamped to [0, 1], times
/// 255, rounded to the nearest code.
pub fn unorm8(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
#[path = "reference_tests.rs"]
mod tests;
