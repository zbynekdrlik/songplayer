//! A received picture, downscaled to what the analysis reads.

/// The recorded picture: `SP-program`'s 1920×1080 at a sixth. The analysis
/// scales every recording to 64 pixels across, so nothing it uses is lost.
pub const WIDTH: usize = 320;
pub const HEIGHT: usize = 180;

/// The luma of a UYVY plane, each output pixel the mean of its block. Luma
/// stays in the wire's video range. `Err` names a size that is not a whole
/// multiple of 320×180, or a plane shorter than its size.
pub fn downscale(
    uyvy: &[u8],
    stride: usize,
    width: usize,
    height: usize,
) -> Result<Vec<u8>, String> {
    let n = width / WIDTH;
    if n == 0 || width != n * WIDTH || height != n * HEIGHT {
        return Err(format!(
            "a {width}x{height} picture is no whole multiple of {WIDTH}x{HEIGHT}"
        ));
    }
    if stride < width * 2 || uyvy.len() < stride * height {
        return Err(format!(
            "a {width}x{height} UYVY picture with a stride of {stride} and {} bytes",
            uyvy.len()
        ));
    }
    let area = (n * n) as u32;
    let mut out = Vec::with_capacity(WIDTH * HEIGHT);
    let mut sums = vec![0u32; WIDTH];
    for rows in uyvy[..stride * height].chunks_exact(stride * n) {
        sums.fill(0);
        for row in rows.chunks_exact(stride) {
            for (sum, block) in sums.iter_mut().zip(row.chunks_exact(n * 2)) {
                // U Y V Y: the luma is every second byte.
                *sum += block
                    .iter()
                    .skip(1)
                    .step_by(2)
                    .map(|&y| u32::from(y))
                    .sum::<u32>();
            }
        }
        out.extend(sums.iter().map(|&sum| ((sum + area / 2) / area) as u8));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A UYVY plane with `luma(x, y)`, chroma 7, padding 255.
    fn plane(w: usize, h: usize, stride: usize, luma: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        let mut out = vec![255; stride * h];
        for y in 0..h {
            for x in 0..w {
                out[y * stride + 2 * x] = 7;
                out[y * stride + 2 * x + 1] = luma(x, y);
            }
        }
        out
    }

    #[test]
    fn a_block_is_the_rounded_mean_of_its_luma() {
        // 2x2 blocks: (0,0) holds 10 10 10 12 = 10.5, rounded up to 11.
        let data = plane(
            640,
            360,
            1280,
            |x, y| if (x, y) == (1, 1) { 12 } else { 10 },
        );
        let small = downscale(&data, 1280, 640, 360).unwrap();
        assert_eq!(small.len(), 320 * 180);
        assert_eq!(small[0], 11);
        assert!(small[1..].iter().all(|&y| y == 10));
        // 10 10 10 11 = 10.25, rounded down.
        let data = plane(
            640,
            360,
            1280,
            |x, y| if (x, y) == (1, 1) { 11 } else { 10 },
        );
        assert_eq!(downscale(&data, 1280, 640, 360).unwrap()[0], 10);
    }

    #[test]
    fn every_block_lands_on_its_own_pixel_whatever_the_stride() {
        // 1080p, each 6x6 block one value; the stride carries padding.
        let of = |x: usize, y: usize| ((x * 7 + y * 13) % 200) as u8;
        let data = plane(1920, 1080, 3904, |x, y| of(x / 6, y / 6));
        let small = downscale(&data, 3904, 1920, 1080).unwrap();
        let want: Vec<u8> = (0..HEIGHT)
            .flat_map(|y| (0..WIDTH).map(move |x| of(x, y)))
            .collect();
        assert!(small == want);
    }

    #[test]
    fn a_picture_of_the_very_size_is_its_luma() {
        let data = plane(320, 180, 640, |x, _| x as u8);
        let small = downscale(&data, 640, 320, 180).unwrap();
        assert_eq!((small[0], small[255], small[320 * 179 + 9]), (0, 255, 9));
    }

    #[test]
    fn a_picture_that_does_not_fit_is_named() {
        let data = vec![0; 3840 * 1080];
        let err = |stride, w, h| downscale(&data, stride, w, h).unwrap_err();
        assert!(err(3840, 1920, 1088).contains("1920x1088 picture is no whole"));
        assert!(err(3840, 1900, 1080).contains("1900x1080 picture is no whole"));
        assert!(err(3840, 0, 0).contains("0x0 picture is no whole"));
        assert!(err(3838, 1920, 1080).contains("stride of 3838"));
        let short = downscale(&data[1..], 3840, 1920, 1080).unwrap_err();
        assert!(short.contains("4147199 bytes"), "{short}");
    }
}
