//! #376: an NV12 picture scaled towards black: the picture half of a
//! presentation item's fade. Limited range, as every picture here: black is
//! Y 16, U = V 128. Integer weights of 1/256, as the program's own blend.

/// Put `nv12` at `gain` (0 = black, 1 = as it is) into `out`, emptied first;
/// the first `luma` bytes are the Y plane (padding included), the rest the UV
/// plane. The picture itself stays whole: it may be held and shown brighter
/// later.
pub fn fade_nv12_into(nv12: &[u8], luma: usize, gain: f32, out: &mut Vec<u8>) {
    let weight = fade_weight(gain);
    let (y, uv) = nv12.split_at(luma.min(nv12.len()));
    out.clear();
    out.extend(y.iter().map(toward(16, weight)));
    out.extend(uv.iter().map(toward(128, weight)));
}

/// The weight of 256 [`fade_nv12_into`] puts a picture at for `gain` (0 =
/// black, 256 = as it is), rounded. #388 review: the faded picture carries
/// it, so its outputs know how much of it is the black (its alpha).
pub fn fade_weight(gain: f32) -> u16 {
    (gain.clamp(0.0, 1.0) * 256.0).round() as u16
}

/// `weight` / 256 of a byte, the rest `black`. At most 255 · 256 + 128, so 16
/// bits hold it and the loop vectorises.
fn toward(black: u16, weight: u16) -> impl Fn(&u8) -> u8 {
    let rest = black * (256 - weight) + 128;
    move |byte| ((u16::from(*byte) * weight + rest) >> 8) as u8
}

#[cfg(test)]
#[path = "nv12_fade_tests.rs"]
mod tests;
