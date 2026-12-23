//! A page's zoom. Chromium keeps its own zoom per host name in the profile,
//! so two pages of one service would share it. Here a page is laid out
//! smaller (or larger) and drawn with that many more (or fewer) pixels per
//! unit, which is the same picture and belongs to the one page.

use crate::protocol::View;

impl View {
    /// Pixels per unit of the page.
    pub fn scale(&self) -> f32 {
        self.zoom_percent.max(1) as f32 / 100.0
    }

    /// The page's size in its own units.
    pub fn units(&self) -> (i32, i32) {
        let units = |px: u32| {
            let units = (u64::from(px) * 100).div_ceil(u64::from(self.zoom_percent.max(1)));
            i32::try_from(units).unwrap_or(i32::MAX)
        };
        (units(self.width), units(self.height))
    }

    /// A pixel of the picture in the page's units.
    pub fn to_units(&self, px: i32) -> i32 {
        let units = i64::from(px) * 100 / i64::from(self.zoom_percent.max(1));
        i32::try_from(units).unwrap_or(i32::MAX)
    }

    /// The page's units in pixels of the picture.
    pub fn to_pixels(&self, units: i32) -> i32 {
        let px = i64::from(units) * i64::from(self.zoom_percent) / 100;
        i32::try_from(px).unwrap_or(i32::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(zoom_percent: u32) -> View {
        View {
            width: 1920,
            height: 1080,
            zoom_percent,
        }
    }

    #[test]
    fn a_zoomed_page_is_laid_out_smaller() {
        assert_eq!(view(100).units(), (1920, 1080));
        assert_eq!(view(150).units(), (1280, 720));
        assert_eq!(view(50).units(), (3840, 2160));
        assert_eq!(view(110).units(), (1746, 982), "never too small");
        assert_eq!(view(150).scale(), 1.5);
        assert_eq!(view(0).units(), (192_000, 108_000));
    }

    #[test]
    fn a_point_is_found_on_the_zoomed_page() {
        assert_eq!(view(150).to_units(300), 200);
        assert_eq!(view(150).to_pixels(200), 300);
        assert_eq!(view(50).to_units(300), 600);
        assert_eq!(view(50).to_pixels(-7), -3);
        assert_eq!(view(1).to_units(i32::MAX), i32::MAX);
        assert_eq!(view(500).to_pixels(i32::MAX), i32::MAX);
    }
}
