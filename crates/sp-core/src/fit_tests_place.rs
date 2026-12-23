//! #392 gap 3: [`cover`], [`stretch`] and [`Place`], an item's placement
//! modes. Every pin comes from a scratch model of the functions.

use super::{Fill, Place, Placement, aspect_fit, cover, stretch};

fn place(w: u32, h: u32, off_x: u32, off_y: u32) -> Placement {
    Placement { w, h, off_x, off_y }
}

/// The whole `w×h` target, the picture scaled to `scaled_w×scaled_h`, cut
/// at `crop_left` / `crop_top`.
fn covers(w: u32, h: u32, scaled_w: u32, crop_left: u32, scaled_h: u32, crop_top: u32) -> Fill {
    Fill {
        place: place(w, h, 0, 0),
        scaled_w,
        crop_left,
        scaled_h,
        crop_top,
    }
}

/// A 4:3 picture covers 16:9 by its width: 2880 rows on MAX, 360 cut off
/// the top and 360 off the bottom; 1440 rows on FHD, 180 each.
#[test]
fn a_4_by_3_picture_covers_by_its_width_cut_top_and_bottom() {
    let max = covers(3840, 2160, 3840, 0, 2880, 360);
    assert_eq!(cover(1440, 1080, 3840, 2160), max);
    assert_eq!(cover(2880, 2160, 3840, 2160), max);
    assert_eq!(
        cover(1440, 1080, 1920, 1080),
        covers(1920, 1080, 1920, 0, 1440, 180)
    );
}

/// A portrait picture covers by its width too: a 9:16 one is 6826 rows tall
/// on MAX (2160·3840/1080 = 6826.6), 2332 cut off the top; a portrait photo
/// imported at 810×1080 is 5120 rows, 1480 off the top.
#[test]
fn a_portrait_picture_covers_by_its_width() {
    assert_eq!(
        cover(1080, 1920, 3840, 2160),
        covers(3840, 2160, 3840, 0, 6826, 2332)
    );
    // 1920·1920/1080 = 3413.3 → 3412 rows; (3412 − 1080)/2 = 1166.
    assert_eq!(
        cover(1080, 1920, 1920, 1080),
        covers(1920, 1080, 1920, 0, 3412, 1166)
    );
    assert_eq!(
        cover(810, 1080, 3840, 2160),
        covers(3840, 2160, 3840, 0, 5120, 1480)
    );
    assert_eq!(
        cover(810, 1080, 1920, 1080),
        covers(1920, 1080, 1920, 0, 2560, 740)
    );
}

/// A wider picture (21:9) covers by its height: its sides are cut off, as
/// many columns left as right.
#[test]
fn a_21_by_9_picture_covers_by_its_height_cut_left_and_right() {
    assert_eq!(
        cover(2560, 1080, 3840, 2160),
        covers(3840, 2160, 5120, 640, 2160, 0)
    );
    assert_eq!(
        cover(2560, 1080, 1920, 1080),
        covers(1920, 1080, 2560, 320, 1080, 0)
    );
}

/// A picture of the target's own aspect covers it whole, nothing cut off:
/// exactly the whole fit.
#[test]
fn a_16_by_9_picture_covers_with_nothing_cut_off() {
    for (sw, sh) in [(1920, 1080), (1280, 720), (3840, 2160)] {
        let whole = covers(3840, 2160, 3840, 0, 2160, 0);
        assert_eq!(cover(sw, sh, 3840, 2160), whole, "{sw}×{sh}");
        assert_eq!(Fill::whole(aspect_fit(sw, sh, 3840, 2160)), whole);
    }
}

/// The first cut is floored to even, so the two sides differ by at most 2:
/// 16 columns over 10 cut 2 left (3 → 2) and 4 right; 8 rows over 4 cut 2
/// and 2. An odd target leaves its last column (row) black.
#[test]
fn the_cuts_are_even_and_an_odd_target_keeps_its_last_column_black() {
    assert_eq!(cover(16, 9, 10, 10), covers(10, 10, 16, 2, 10, 0));
    assert_eq!(cover(7, 7, 9, 5), covers(8, 4, 8, 0, 8, 2));
    // 5·5/3 = 8 columns over the 7-wide target's 6: (8 − 6)/2 = 1 → 0.
    assert_eq!(cover(5, 3, 7, 5), covers(6, 4, 8, 0, 4, 0));
    // 5·7/3 = 11 rows → 10, over 4: (10 − 4)/2 = 3 → 2.
    assert_eq!(cover(3, 5, 7, 5), covers(6, 4, 6, 0, 10, 2));
    assert_eq!(cover(3, 4, 2, 8), covers(2, 8, 6, 2, 8, 0));
    assert_eq!(cover(4, 3, 8, 2), covers(8, 2, 8, 0, 6, 2));
}

#[test]
fn a_covered_picture_keeps_at_least_two_pixels() {
    // Under a 1×1 target it overhangs at 2×2, like `aspect_fit`.
    assert_eq!(cover(1, 2, 1, 1), covers(2, 2, 2, 0, 2, 0));
    // 1×3 into 2×2: 6 rows, the middle 2.
    assert_eq!(cover(1, 3, 2, 2), covers(2, 2, 2, 0, 6, 2));
}

#[test]
fn a_scaled_side_past_u32_is_capped() {
    assert_eq!(
        cover(1, u32::MAX, 3840, 2160),
        covers(3840, 2160, 3840, 0, 4_294_967_294, 2_147_482_566)
    );
    assert_eq!(
        cover(u32::MAX, 1, 3840, 2160),
        covers(3840, 2160, 4_294_967_294, 2_147_481_726, 2160, 0)
    );
}

#[test]
fn a_degenerate_source_covers_nothing() {
    let zero = Fill::whole(place(0, 0, 4, 6));
    for (sw, sh) in [(0, 2), (2, 0)] {
        assert_eq!(cover(sw, sh, 10, 14), zero, "{sw}×{sh}");
        assert_eq!(stretch(sw, sh, 10, 14), zero, "{sw}×{sh}");
    }
}

/// Stretched, any picture is the whole target with nothing cut off; an odd
/// target keeps its last column and row black, a tiny one overhangs at 2×2.
#[test]
fn a_stretched_picture_is_the_whole_target() {
    let max = Fill::whole(place(3840, 2160, 0, 0));
    for (sw, sh) in [(1080, 1920), (1440, 1080), (2560, 1080), (1920, 1080)] {
        assert_eq!(stretch(sw, sh, 3840, 2160), max, "{sw}×{sh}");
    }
    assert_eq!(
        stretch(1080, 1920, 1920, 1080),
        covers(1920, 1080, 1920, 0, 1080, 0)
    );
    assert_eq!(stretch(7, 7, 9, 5), covers(8, 4, 8, 0, 4, 0));
    assert_eq!(stretch(1, 2, 1, 1), covers(2, 2, 2, 0, 2, 0));
}

/// Each mode names its rule; the target's own rule is the target's to
/// apply (`None`).
#[test]
fn each_place_names_its_rule() {
    let (sw, sh, dw, dh) = (2560, 1080, 1920, 1080);
    assert_eq!(Place::Target.fill(sw, sh, dw, dh), None);
    assert_eq!(
        Place::Fit.fill(sw, sh, dw, dh),
        Some(Fill::whole(aspect_fit(sw, sh, dw, dh)))
    );
    assert_eq!(
        Place::Fill.fill(sw, sh, dw, dh),
        Some(cover(sw, sh, dw, dh))
    );
    assert_eq!(
        Place::Stretch.fill(sw, sh, dw, dh),
        Some(stretch(sw, sh, dw, dh))
    );
    assert_eq!(Place::default(), Place::Target);
}
