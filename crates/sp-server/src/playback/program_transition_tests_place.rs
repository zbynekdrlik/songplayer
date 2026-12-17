//! #392 gap 3: the CPU canvas places a presentation item's picture by its
//! mode (`FitPlan::placed`): `Fill` covers the destination, its taps sample
//! the picture's middle part (columns or rows), `Stretch` covers it whole,
//! `Fit` / `Target` keep the whole picture. Every pin comes from a scratch
//! model of the plan; the fused kernel paints the same bytes in every band
//! count.

use super::super::{FitPlan, Layout, MAX_MIX_BANDS, Paint, Side, Tap, mix_nv12_into};
use super::{FROM_4X2, L_4X2, tight};
use crate::playback::band_pool::BandPool;
use crate::playback::nv12_fit::Place;

/// `src` (a `src_layout` picture) placed into `dst` by `place`: the plan's
/// reference (`apply`), checked against the fused kernel in every band
/// count.
fn placed(src: &[u8], src_layout: Layout, dst: Layout, place: Place) -> Vec<u8> {
    let plan = FitPlan::placed(src_layout, dst, place);
    let mut out = Vec::new();
    plan.apply(src, &mut out);
    assert_eq!(out.len(), dst.len, "exactly the destination's bytes");
    for bands in 1..=MAX_MIX_BANDS {
        let pool = BandPool::new("place-test", bands);
        let mut fused = Vec::new();
        mix_nv12_into(dst, Paint::Fit(Side::Fitted(&plan, src)), &pool, &mut fused);
        assert_eq!(fused, out, "the fused fit in {bands} bands");
    }
    out
}

/// A 4:1 picture filled into a 2:1 destination at scale 1: exactly its
/// middle four columns (2..6) and its middle two chroma pairs, no bar.
#[test]
fn a_filled_wide_picture_shows_its_middle_columns() {
    let src: Vec<u8> = (10..26).chain(100..108).collect();
    assert_eq!(
        placed(&src, tight(8, 2), tight(4, 2), Place::Fill),
        [12, 13, 14, 15, 20, 21, 22, 23, 102, 103, 104, 105]
    );
    let plan = FitPlan::placed(tight(8, 2), tight(4, 2), Place::Fill);
    assert_eq!(plan.rect(), (0, 0, 4, 2), "the whole destination");
}

/// A 1:2 picture filled into a 2:1 destination: 8 scaled rows, the two
/// from row 2 shown (its first cut floored to even), every column.
#[test]
fn a_filled_tall_picture_shows_its_middle_rows() {
    let src = [20, 40, 60, 80, 100, 120, 140, 160, 200, 210, 220, 230];
    assert_eq!(
        placed(&src, tight(2, 4), tight(4, 2), Place::Fill),
        [50, 55, 65, 70, 70, 75, 85, 90, 205, 215, 205, 215]
    );
    // Fitted, the same picture keeps its whole rows, two columns of bar.
    assert_eq!(
        placed(&src, tight(2, 4), tight(4, 2), Place::Fit),
        [40, 60, 16, 16, 120, 140, 16, 16, 210, 220, 128, 128]
    );
}

/// Stretched, a picture covers the destination whole, every row and
/// column of it scaled on its own axis.
#[test]
fn a_stretched_picture_covers_the_destination() {
    let src = [20, 40, 60, 80, 100, 120, 140, 160, 200, 210, 220, 230];
    assert_eq!(
        placed(&src, tight(2, 4), tight(4, 2), Place::Stretch),
        [40, 45, 55, 60, 120, 125, 135, 140, 210, 220, 210, 220]
    );
    let plan = FitPlan::placed(L_4X2, tight(8, 4), Place::Stretch);
    assert_eq!(plan.rect(), (0, 0, 8, 4));
    assert_eq!(
        placed(&FROM_4X2, L_4X2, tight(8, 4), Place::Stretch),
        [
            16, 20, 28, 40, 56, 73, 91, 100, 44, 52, 67, 82, 99, 99, 83, 75, 100, 115, 144, 167,
            184, 150, 67, 25, 128, 146, 182, 209, 226, 176, 59, 0, 128, 128, 119, 156, 100, 212,
            90, 240, 128, 128, 119, 156, 100, 212, 90, 240,
        ]
    );
}

/// A song's picture (`Target`) and a fitted one place alike on the canvas
/// (`aspect_fit`, the canvas's own rule), and the plan for a destination
/// under 2 columns keeps its capped taps exactly as before (the cap taken
/// off the scaled width, not added to it).
#[test]
fn a_fitted_picture_is_placed_like_a_song_s() {
    let src = [20, 40, 60, 80, 100, 120, 140, 160, 200, 210, 220, 230];
    let fit = placed(&src, tight(2, 4), tight(4, 2), Place::Fit);
    assert_eq!(placed(&src, tight(2, 4), tight(4, 2), Place::Target), fit);
    let tiny = FitPlan::new(L_4X2, tight(1, 2));
    assert_eq!(tiny.rect(), (0, 0, 1, 2));
    assert_eq!(
        tiny.luma,
        [Tap {
            i0: 1,
            i1: 2,
            w: 128
        }]
    );
}
