//! NDI's UYVY picture as the program's NV12.

/// Convert one UYVY (4:2:2, `U0 Y0 V0 Y1` per two pixels) picture into NV12
/// (4:2:0: the `width × height` luma plane, then `height / 2` rows of
/// interleaved `U V`), written into `out` (cleared first, its capacity kept).
/// Chroma is subsampled vertically by averaging each row pair, rounding half
/// up. Rows are `stride` bytes apart (padding ignored). The last row may
/// end with its last pixel (`src` can begin inside a wider picture). Returns
/// `false` (with `out` cleared) for a zero or odd size, a stride under
/// `2 × width`, or a `src` that is shorter.
pub fn uyvy_to_nv12(
    src: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    out: &mut Vec<u8>,
) -> bool {
    out.clear();
    let row = width * 2;
    if width == 0
        || height == 0
        || width % 2 == 1
        || height % 2 == 1
        || stride < row
        || src.len() < stride * (height - 1) + row
    {
        return false;
    }
    let luma_len = width * height;
    out.resize(luma_len + luma_len / 2, 0);
    let (luma, chroma) = out.split_at_mut(luma_len);
    for (y, dst) in luma.chunks_exact_mut(width).enumerate() {
        let line = &src[y * stride..y * stride + row];
        for (d, px) in dst.iter_mut().zip(line.as_chunks::<2>().0.iter()) {
            *d = px[1];
        }
    }
    for (pair, dst) in chroma.chunks_exact_mut(width).enumerate() {
        let top = &src[2 * pair * stride..2 * pair * stride + row];
        let bottom = &src[(2 * pair + 1) * stride..(2 * pair + 1) * stride + row];
        let pairs = top
            .as_chunks::<4>()
            .0
            .iter()
            .zip(bottom.as_chunks::<4>().0.iter());
        for (d, (a, b)) in dst.as_chunks_mut::<2>().0.iter_mut().zip(pairs) {
            d[0] = avg(a[0], b[0]);
            d[1] = avg(a[2], b[2]);
        }
    }
    true
}

/// Added before halving a chroma pair's sum: the mean rounds half UP.
const CHROMA_ROUND: u16 = 1;

/// The rounded mean of two chroma samples.
fn avg(a: u8, b: u8) -> u8 {
    ((u16::from(a) + u16::from(b) + CHROMA_ROUND) / 2) as u8
}

#[cfg(test)]
#[path = "uyvy_tests.rs"]
mod tests;
