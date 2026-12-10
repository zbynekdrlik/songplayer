//! #376: an NV12 picture scaled towards black, in place: the picture half of
//! a presentation item's fade. Limited range, as every picture here: black is
//! Y 16, U = V 128. Integer weights of 1/256, as the program's own blend.

/// Scale `nv12` to `gain` (0 = black, 1 = untouched); its first `luma` bytes
/// are the Y plane (padding included), the rest the UV plane.
pub fn fade_nv12(nv12: &mut [u8], luma: usize, gain: f32) {
    let weight = (gain.clamp(0.0, 1.0) * 256.0).round() as u16;
    if weight == 256 {
        return;
    }
    let (y, uv) = nv12.split_at_mut(luma.min(nv12.len()));
    toward(y, 16, weight);
    toward(uv, 128, weight);
}

/// `weight` / 256 of each byte, the rest `black`. At most 255 · 256 + 128,
/// so 16 bits hold it and the loop vectorises.
fn toward(plane: &mut [u8], black: u16, weight: u16) {
    let rest = black * (256 - weight) + 128;
    for byte in plane {
        *byte = ((u16::from(*byte) * weight + rest) >> 8) as u8;
    }
}

#[cfg(test)]
#[path = "nv12_fade_tests.rs"]
mod tests;
