//! Reading parts of a picture of the page.

use crate::report::Rgb;

/// Where a picture's pixels are read from.
pub trait Pixels {
    fn size(&self) -> (u32, u32);
    /// A part of the picture, tightly packed BGRA.
    fn part(&mut self, x: u32, y: u32, width: u32, height: u32) -> Result<Vec<u8>, String>;
}

/// The buffer `OnPaint` hands over: BGRA, no padding.
pub struct Buffer<'a> {
    pub bytes: &'a [u8],
    pub width: u32,
    pub height: u32,
}

/// The part must lie inside the picture.
pub fn check_part(size: (u32, u32), x: u32, y: u32, w: u32, h: u32) -> Result<(), String> {
    let fits = |from: u32, length: u32, all: u32| {
        length > 0 && from.checked_add(length).is_some_and(|end| end <= all)
    };
    if fits(x, w, size.0) && fits(y, h, size.1) {
        Ok(())
    } else {
        Err(format!(
            "{w}x{h} at {x},{y} is outside a picture of {}x{}",
            size.0, size.1
        ))
    }
}

impl Pixels for Buffer<'_> {
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn part(&mut self, x: u32, y: u32, width: u32, height: u32) -> Result<Vec<u8>, String> {
        check_part(self.size(), x, y, width, height)?;
        let mut out = Vec::with_capacity((width * height * 4) as usize);
        for row in y..y + height {
            let from = (row as usize * self.width as usize + x as usize) * 4;
            let line = self.bytes.get(from..from + width as usize * 4);
            out.extend_from_slice(line.ok_or("the picture's buffer is too short")?);
        }
        Ok(out)
    }
}

/// One pixel, as red, green, blue.
pub fn pixel(source: &mut dyn Pixels, x: i32, y: i32) -> Result<Rgb, String> {
    let to = |v: i32| u32::try_from(v).map_err(|_| format!("the pixel {x},{y}"));
    let p = source.part(to(x)?, to(y)?, 1, 1)?;
    Ok([p[2], p[1], p[0]])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3 x 2 pixels; the blue of each one is its index.
    fn bytes() -> Vec<u8> {
        (0..6).flat_map(|i| [i, 100 + i, 200 + i, 255]).collect()
    }

    fn picture(bytes: &[u8]) -> Buffer<'_> {
        Buffer {
            bytes,
            width: 3,
            height: 2,
        }
    }

    #[test]
    fn a_part_is_cut_out_without_its_neighbours() {
        let bytes = bytes();
        let part = picture(&bytes).part(1, 0, 2, 2).unwrap();
        let blues: Vec<u8> = part.iter().step_by(4).copied().collect();
        assert_eq!(blues, [1, 2, 4, 5]);
        assert_eq!(part.len(), 16);
    }

    #[test]
    fn a_pixel_is_red_green_blue() {
        let bytes = bytes();
        assert_eq!(pixel(&mut picture(&bytes), 2, 1), Ok([205, 105, 5]));
    }

    #[test]
    fn nothing_outside_the_picture_is_read() {
        let bytes = bytes();
        for (x, y, w, h) in [(3, 0, 1, 1), (0, 2, 1, 1), (2, 0, 2, 1), (0, 0, 0, 1)] {
            assert!(picture(&bytes).part(x, y, w, h).is_err(), "{x},{y} {w}x{h}");
        }
        assert!(picture(&bytes).part(u32::MAX, 0, 2, 1).is_err());
        assert!(pixel(&mut picture(&bytes), -1, 0).is_err());
        // The buffer is shorter than its size says.
        assert!(picture(&bytes[..20]).part(0, 1, 3, 1).is_err());
    }
}
