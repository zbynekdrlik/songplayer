//! #279 P3b: the small picture beside a ring slot's (pure). The live preview
//! and its thumbnail read bytes, and a GPU-resident picture has none in CPU
//! memory. While somebody watches, the ring's writer also draws the slot into
//! a small NV12 of its own and copies that where the CPU can read it
//! (`win/small.rs`): under the slot's key, so nobody else ever takes the key
//! the compositor needs. The producer reads it a few pictures later
//! (`paced_producer.rs`), when the graphics card is done with it.
//!
//! Each sample is the nearest one, as the preview takes them from a CPU
//! picture (`preview_stream::letterbox_nv12_into`): a song's preview looks
//! the same whatever decoded it.

use sp_core::fit::aspect_fit;

/// The preview's own size: a small picture is never larger.
pub const SMALL_MOST: (u32, u32) = (640, 360);

/// The size of the small picture of a `w`×`h` one: its aspect, both sides
/// even, never enlarged.
pub fn small_size((w, h): (u32, u32)) -> (u32, u32) {
    let fit = aspect_fit(w, h, w.min(SMALL_MOST.0), h.min(SMALL_MOST.1));
    (fit.w, fit.h)
}

/// The planes of a `w`×`h` NV12 picture: the luma, and the colour pairs at
/// half the size.
pub fn planes((w, h): (u32, u32)) -> [(u32, u32); 2] {
    [(w, h), (w / 2, h / 2)]
}

/// One plane's constant buffer (`small.hlsl`): the sizes it is drawn from
/// and into, each a little-endian u32.
pub fn constants_bytes(from: (u32, u32), to: (u32, u32)) -> [u8; 16] {
    let mut bytes = [0; 16];
    let values = [from.0, from.1, to.0, to.1];
    for (out, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(values) {
        *out = value.to_le_bytes();
    }
    bytes
}

/// The CPU model of the two draws: the small picture of the `size` NV12
/// picture `nv12`, whose rows lie `stride` bytes apart.
pub fn reference(size: (u32, u32), stride: usize, nv12: &[u8]) -> Vec<u8> {
    let small = small_size(size);
    let mut out = Vec::new();
    let mut plane_at = 0;
    for ((from, to), texel) in planes(size).into_iter().zip(planes(small)).zip([1, 2]) {
        for y in 0..to.1 {
            let row = plane_at + (y * from.1 / to.1) as usize * stride;
            for x in 0..to.0 {
                let at = row + (x * from.0 / to.0) as usize * texel;
                out.extend_from_slice(&nv12[at..at + texel]);
            }
        }
        plane_at += from.1 as usize * stride;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_picture_keeps_the_aspect_and_never_grows() {
        for (of, small) in [
            ((3840, 2160), (640, 360)),
            ((3840, 1600), (640, 266)),
            ((1440, 1080), (480, 360)),
            ((1080, 1920), (202, 360)),
            ((640, 360), (640, 360)),
            ((320, 180), (320, 180)),
            ((63, 35), (62, 34)),
        ] {
            assert_eq!(small_size(of), small, "{of:?}");
        }
    }

    #[test]
    fn each_sample_is_the_nearest_one_of_its_plane() {
        // 1280×720 → 640×360: every second one, each value telling its place.
        let (w, h, stride) = (1280usize, 720usize, 1300usize);
        let value = |x: usize, y: usize| (x * 3 + y * 7) as u8;
        let mut nv12 = vec![0; stride * h * 3 / 2];
        for y in 0..h * 3 / 2 {
            for x in 0..w {
                nv12[y * stride + x] = value(x, y);
            }
        }
        let small = reference((1280, 720), stride, &nv12);
        assert_eq!(small.len(), 640 * 360 * 3 / 2);
        for (x, y) in [(0, 0), (1, 0), (639, 359), (100, 77)] {
            assert_eq!(small[y * 640 + x], value(2 * x, 2 * y), "luma {x},{y}");
        }
        for (x, y) in [(0, 0), (1, 0), (319, 179), (50, 33)] {
            let at = 640 * 360 + y * 640 + 2 * x;
            let from = (4 * x, h + 2 * y);
            let pair = [value(from.0, from.1), value(from.0 + 1, from.1)];
            assert_eq!(small[at..at + 2], pair, "colour {x},{y}");
        }
    }

    #[test]
    fn the_constants_are_four_numbers() {
        let bytes = constants_bytes((3840, 2160), (640, 360));
        assert_eq!(
            bytes,
            [0, 15, 0, 0, 112, 8, 0, 0, 128, 2, 0, 0, 104, 1, 0, 0]
        );
        assert_eq!(planes((640, 360)), [(640, 360), (320, 180)]);
    }
}
