//! #415: a web page's picture for the program (pure): the page host draws it
//! into shared BGRA or RGBA textures, `PageReader` (`win/page.rs`) converts
//! one to NV12 on the graphics card and reads that back, 1.5 bytes a pixel
//! instead of 4 over the memory bus (#251). Here are the sizes and the CPU
//! model the WARP test compares with. The conversion is [`crate::uyvy`]'s.

use crate::error::GpuError;
use crate::uyvy::{convert, rows_f32, unorm};

/// How many codes a correct GPU may be off [`reference`] (as `UYVY_TOLERANCE`).
pub const PAGE_TOLERANCE: u8 = 1;

/// The colour texture's size for a page of `width`×`height`. Both are even
/// (`sp_core::web_page::WebPage::checked`); a page of another size is refused.
pub fn chroma_size(width: u32, height: u32) -> Result<(u32, u32), GpuError> {
    let even = |v: u32| v > 0 && v.is_multiple_of(2);
    if !even(width) || !even(height) {
        return Err(GpuError::NoObject {
            call: "a page's picture (its size is not even)",
        });
    }
    Ok((width / 2, height / 2))
}

/// The NV12 of `rgb` (`width`×`height` pixels as r, g, b codes, rows packed):
/// the luma rows, then the Cb/Cr rows.
pub fn reference(rgb: &[[u8; 3]], width: usize) -> Vec<u8> {
    let [to_y, to_u, to_v] = rows_f32();
    let real = |p: &[u8; 3]| p.map(unorm);
    let mut out: Vec<u8> = rgb.iter().map(|p| convert(to_y, real(p))).collect();
    let rows: Vec<&[[u8; 3]]> = rgb.chunks_exact(width).collect();
    for two in rows.as_chunks::<2>().0 {
        for x in (0..width).step_by(2) {
            let four = [two[0][x], two[0][x + 1], two[1][x], two[1][x + 1]].map(|p| real(&p));
            let mean = [0, 1, 2].map(|c| four.iter().map(|p| p[c]).sum::<f32>() * 0.25);
            out.extend([convert(to_u, mean), convert(to_v, mean)]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_colours_and_the_average_of_four() {
        let (white, black, red) = ([255; 3], [0; 3], [255, 0, 0]);
        assert_eq!(reference(&[white; 4], 2), [235, 235, 235, 235, 128, 128]);
        assert_eq!(reference(&[black; 4], 2), [16, 16, 16, 16, 128, 128]);
        assert_eq!(reference(&[red; 4], 2), [63, 63, 63, 63, 102, 240]);
        // Two red of four: half way to grey.
        let half = reference(&[red, black, black, red], 2);
        assert_eq!(half, [63, 16, 16, 63, 115, 184]);
        // Two colour samples of a row, in order.
        let wide = [red, red, black, black, red, red, black, black];
        assert_eq!(reference(&wide, 4)[8..], [102, 240, 128, 128]);
    }

    #[test]
    fn a_page_of_odd_size_is_refused() {
        assert_eq!(chroma_size(1920, 700), Ok((960, 350)));
        for (w, h) in [(1919, 700), (1920, 701), (0, 2), (2, 0)] {
            assert!(chroma_size(w, h).is_err(), "{w}x{h}");
        }
    }
}
