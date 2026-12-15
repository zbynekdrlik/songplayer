//! Tests for SP-program's UYVA picture (#388). Every expected byte is
//! worked out by hand from the module doc's rules.

use super::{Cover, Rect, alpha8, nv12_to_uyva_into, straight, uyva_len};
use crate::playback::band_pool::BandPool;
use crate::playback::program_transition::{FitPlan, Layout, Paint, Q8_ONE, Side, cover_of};

/// An 8×2 NV12 canvas, stride 8: luma rows 10..=17 and 20..=27, one chroma
/// row of four U/V pairs (100, 150), (101, 151), (102, 152), (103, 153).
fn canvas() -> (Layout, Vec<u8>) {
    let layout = Layout {
        width: 8,
        height: 2,
        stride: 8,
        len: 24,
    };
    let mut nv12: Vec<u8> = (10..18).chain(20..28).collect();
    for i in 0..4 {
        nv12.extend([100 + i, 150 + i]);
    }
    (layout, nv12)
}

fn convert(layout: Layout, nv12: &[u8], cover: &Cover, bands: usize) -> Vec<u8> {
    let pool = BandPool::new("uyva-test", bands);
    let mut out = vec![0xAB];
    nv12_to_uyva_into(layout, nv12, cover, &pool, &mut out);
    assert_eq!(out.remove(0), 0xAB, "appended after what `out` held");
    out
}

/// `cover` with one side.
fn one_side(rect: Rect, q8: u32) -> Cover {
    Cover {
        black_q8: 0,
        sides: [Some((rect, q8)), None],
    }
}

#[test]
fn a_uyva_picture_is_three_bytes_a_pixel_the_alpha_plane_last() {
    assert_eq!(uyva_len(1920, 1080), 6_220_800);
    assert_eq!(uyva_len(8, 2), 48);
}

#[test]
fn the_alpha_byte_is_the_q8_weight_rounded_to_full_range() {
    assert_eq!(alpha8(0), 0);
    assert_eq!(alpha8(1), 1, "0.996 rounds up");
    assert_eq!(alpha8(64), 64, "63.75");
    assert_eq!(alpha8(128), 128, "127.5 rounds up");
    assert_eq!(alpha8(192), 191, "191.25");
    assert_eq!(alpha8(256), 255);
    assert_eq!(alpha8(300), 255, "capped at all");
}

#[test]
fn a_premultiplied_code_is_divided_by_alpha_around_its_black() {
    assert_eq!(straight(16, 16, 128), 16, "the black stays black");
    assert_eq!(straight(60, 16, 128), 104, "16 + 44 / 0.5");
    assert_eq!(straight(100, 128, 64), 16, "128 - 28 / 0.25");
    assert_eq!(straight(130, 128, 192), 131, "128 + 2.67, rounded");
    assert_eq!(straight(200, 16, 64), 255, "saturated high");
    assert_eq!(straight(10, 16, 128), 4, "below the black, saturated low");
    assert_eq!(straight(2, 16, 32), 0, "saturated at 0");
    // #388 review item 8 (camera-box): alpha 0 is the black, whatever was
    // painted there, so a receiver that drops the alpha shows black bars.
    assert_eq!(straight(60, 16, 0), 16, "alpha 0: the luma's black");
    assert_eq!(straight(200, 128, 0), 128, "alpha 0: the chroma's black");
    assert_eq!(straight(60, 16, 256), 60, "alpha 1: as it is");
    assert_eq!(straight(60, 16, 400), 60, "over 1: as it is");
}

#[test]
fn the_alpha_is_the_black_plus_every_covering_side() {
    let rect = Rect {
        x0: 2,
        y0: 1,
        w: 4,
        h: 2,
    };
    let cover = Cover {
        black_q8: 64,
        sides: [Some((rect, 192)), Some((Rect::whole(8, 4), 128))],
    };
    assert_eq!(cover.alpha_q8(0, 0), 192, "the black + the whole side");
    assert_eq!(cover.alpha_q8(2, 1), 256, "all three, capped");
    assert_eq!(cover.alpha_q8(5, 2), 256, "the rectangle's last pixel");
    assert_eq!(cover.alpha_q8(6, 1), 192, "right of the rectangle");
    assert_eq!(cover.alpha_q8(1, 1), 192, "left of it");
    assert_eq!(cover.alpha_q8(3, 0), 192, "above it");
    assert_eq!(cover.alpha_q8(3, 3), 192, "below it");
    let bars = one_side(rect, Q8_ONE);
    assert_eq!(bars.alpha_q8(3, 2), 256, "a picture");
    assert_eq!(bars.alpha_q8(7, 2), 0, "its bar");
    assert_eq!(Cover::opaque().alpha_q8(7, 3), 256);
}

#[test]
fn an_opaque_canvas_picture_is_its_bytes_as_uyvy_with_alpha_255() {
    let (layout, nv12) = canvas();
    let out = convert(layout, &nv12, &Cover::opaque(), 1);
    assert_eq!(out.len(), 48);
    #[rustfmt::skip]
    let want_uyvy = [
        100, 10, 150, 11,  101, 12, 151, 13,  102, 14, 152, 15,  103, 16, 153, 17,
        100, 20, 150, 21,  101, 22, 151, 23,  102, 24, 152, 25,  103, 26, 153, 27,
    ];
    assert_eq!(out[..32], want_uyvy, "each row takes the one chroma row");
    assert_eq!(out[32..], [255; 16], "opaque");
}

/// #388 review item 8: where the cover leaves alpha 0 the colour is the
/// black whatever the canvas holds there (this canvas is not black in its
/// bars: the kernel's black bars make no difference on the wire).
#[test]
fn a_pillarbox_s_bars_are_transparent_black_and_its_picture_untouched() {
    let (layout, nv12) = canvas();
    let rect = Rect {
        x0: 2,
        y0: 0,
        w: 4,
        h: 2,
    };
    let out = convert(layout, &nv12, &one_side(rect, Q8_ONE), 1);
    let opaque = convert(layout, &nv12, &Cover::opaque(), 1);
    for row in [0, 16] {
        assert_eq!(out[row..row + 4], [128, 16, 128, 16], "row {row}: a bar");
        assert_eq!(
            out[row + 4..row + 12],
            opaque[row + 4..row + 12],
            "the picture"
        );
        assert_eq!(
            out[row + 12..row + 16],
            [128, 16, 128, 16],
            "row {row}: a bar"
        );
    }
    let row = [0, 0, 255, 255, 255, 255, 0, 0];
    assert_eq!(out[32..40], row);
    assert_eq!(out[40..], row);
}

/// Only one side of a fade covers the bars of the other: its colour there
/// is made straight (divided by its weight), its alpha the weight.
#[test]
fn where_one_side_of_a_fade_covers_the_colour_is_straight() {
    let (layout, nv12) = canvas();
    let middle = Rect {
        x0: 2,
        y0: 0,
        w: 4,
        h: 2,
    };
    let cover = Cover {
        black_q8: 0,
        sides: [Some((Rect::whole(8, 2), 128)), Some((middle, 128))],
    };
    let out = convert(layout, &nv12, &cover, 1);
    // Pair 0 (columns 0, 1) at α 0.5: U 128 - 28·2 = 72, Y 16 - 6·2 = 4,
    // V 128 + 22·2 = 172, Y 16 - 5·2 = 6. Pair 1 (columns 2, 3): both
    // sides, as it is. Pair 3 (columns 6, 7): U 128 - 25·2 = 78, Y
    // 16 - 0 = 16, V 128 + 25·2 = 178, Y 16 + 1·2 = 18.
    assert_eq!(out[..4], [72, 4, 172, 6]);
    assert_eq!(out[4..8], [101, 12, 151, 13]);
    assert_eq!(out[12..16], [78, 16, 178, 18]);
    assert_eq!(out[32..40], [128, 128, 255, 255, 255, 255, 128, 128]);
}

/// The bands only share out the rows: any band count gives the same bytes.
#[test]
fn the_bands_change_nothing() {
    let (layout, nv12) = canvas();
    let cover = Cover {
        black_q8: 64,
        sides: [
            Some((
                Rect {
                    x0: 2,
                    y0: 1,
                    w: 4,
                    h: 1,
                },
                192,
            )),
            None,
        ],
    };
    let one = convert(layout, &nv12, &cover, 1);
    assert_eq!(convert(layout, &nv12, &cover, 2), one);
    assert_eq!(convert(layout, &nv12, &cover, 3), one, "an empty band");
    assert_eq!(one[32..40], [64; 8], "row 0: the black alone");
    assert_eq!(one[40..], [64, 64, 255, 255, 255, 255, 64, 64]);
}

/// A picture that is not whole NV12 for the canvas converts as the black
/// (its alpha still by the cover); an odd last column is the black too.
#[test]
fn a_picture_that_is_not_whole_is_the_black() {
    let (layout, nv12) = canvas();
    let out = convert(layout, &nv12[..23], &Cover::opaque(), 2);
    assert_eq!(out[..32], [128, 16, 128, 16].repeat(8)[..]);
    assert_eq!(out[32..], [255; 16]);
    let odd = Layout {
        width: 3,
        height: 2,
        stride: 4,
        len: 12,
    };
    let nv12 = [30, 31, 32, 0, 40, 41, 42, 0, 110, 160, 111, 161];
    let out = convert(odd, &nv12, &Cover::opaque(), 1);
    assert_eq!(out.len(), 18);
    assert_eq!(out[..6], [110, 30, 160, 31, 128, 16]);
    assert_eq!(out[6..12], [110, 40, 160, 41, 128, 16]);
    assert_eq!(out[12..], [255; 6]);
    let narrow = Layout { stride: 3, ..odd };
    let out = convert(narrow, &nv12, &Cover::opaque(), 1);
    assert_eq!(
        out[..6],
        [128, 16, 128, 16, 128, 16],
        "a stride with no room"
    );
}

/// #388: the cover of a paint is the kernel's own sides: a canvas picture
/// covers the canvas, a fitted one its plan's rectangle, the black and a
/// side the fit cannot draw add to the black's weight.
#[test]
fn a_paint_s_cover_follows_its_sides() {
    let dst = Layout {
        width: 8,
        height: 2,
        stride: 8,
        len: 24,
    };
    // A 2×2 picture fitted into 8×2: a 2×2 square at column 2 (centred on
    // an even offset: (8 − 2) / 2 = 3 → 2).
    let src = Layout {
        width: 2,
        height: 2,
        stride: 2,
        len: 6,
    };
    let plan = FitPlan::new(src, dst);
    let (x0, y0, w, h) = plan.rect();
    let square = Rect {
        x0: x0 as u32,
        y0: y0 as u32,
        w,
        h,
    };
    assert_eq!(
        square,
        Rect {
            x0: 2,
            y0: 0,
            w: 2,
            h: 2
        }
    );
    let picture = [0u8; 6];
    let fitted = Side::Fitted(&plan, &picture);
    assert_eq!(cover_of(dst, Paint::Fit(fitted)), one_side(square, Q8_ONE));
    let same = Side::Same(&picture);
    assert_eq!(
        cover_of(dst, Paint::Fit(same)),
        one_side(Rect::whole(8, 2), Q8_ONE)
    );
    let short = Side::Fitted(&plan, &picture[..5]);
    assert_eq!(cover_of(dst, Paint::Fit(short)).black_q8, Q8_ONE);
    assert_eq!(cover_of(dst, Paint::Fit(short)).sides, [None, None]);
    let to_black = Paint::Fade {
        from: fitted,
        to: Side::Black,
        weight: 64,
    };
    assert_eq!(
        cover_of(dst, to_black),
        Cover {
            black_q8: 64,
            sides: [Some((square, 192)), None],
        }
    );
    let from_black = Paint::Fade {
        from: Side::Black,
        to: same,
        weight: 300,
    };
    assert_eq!(
        cover_of(dst, from_black),
        Cover {
            black_q8: 0,
            sides: [None, Some((Rect::whole(8, 2), 256))],
        },
        "the weight capped at all-`to`"
    );
    let both = Paint::Fade {
        from: same,
        to: fitted,
        weight: 128,
    };
    assert_eq!(
        cover_of(dst, both),
        Cover {
            black_q8: 0,
            sides: [Some((Rect::whole(8, 2), 128)), Some((square, 128))],
        }
    );
}

/// #388 review: a side faded over black on its own (an item's fade, its
/// bytes darkened on the producer) is that much black over the whole
/// canvas: of its weight q only q·g/256 (rounded) covers its rectangle, the
/// rest goes to the black. A gain of 256 changes nothing; a missing side
/// takes no gain.
#[test]
fn a_faded_side_s_rest_is_black_over_the_whole_canvas() {
    let rect = Rect {
        x0: 2,
        y0: 0,
        w: 4,
        h: 2,
    };
    let plain = one_side(rect, Q8_ONE);
    assert_eq!(plain.faded([Q8_ONE, 7]), plain, "no fade, no change");
    let quarter = plain.faded([64, Q8_ONE]);
    assert_eq!(
        quarter,
        Cover {
            black_q8: 192,
            sides: [Some((rect, 64)), None],
        }
    );
    assert_eq!(quarter.alpha_q8(0, 0), 192, "a bar: the fade's black");
    assert_eq!(quarter.alpha_q8(3, 1), 256, "the picture stays opaque");
    assert_eq!(plain.faded([0, 0]).alpha_q8(0, 0), 256, "all black");
    // A fade at 3/4 from a song into a photo at 1/2 of its own fade: the
    // photo's 64 → 32 covered (rounded half up of 32), 32 black.
    let fade = Cover {
        black_q8: 0,
        sides: [Some((Rect::whole(8, 2), 192)), Some((rect, 64))],
    };
    assert_eq!(
        fade.faded([Q8_ONE, 128]),
        Cover {
            black_q8: 32,
            sides: [Some((Rect::whole(8, 2), 192)), Some((rect, 32))],
        }
    );
    assert_eq!(
        one_side(rect, 3).faded([128, Q8_ONE]),
        Cover {
            black_q8: 1,
            sides: [Some((rect, 2)), None],
        },
        "1.5 rounds half up"
    );
    let missing = Cover {
        black_q8: 64,
        sides: [None, Some((rect, 192))],
    };
    assert_eq!(missing.faded([0, Q8_ONE]), missing, "a missing side");
}
