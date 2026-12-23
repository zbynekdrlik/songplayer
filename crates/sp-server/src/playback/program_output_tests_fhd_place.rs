//! #392 gap 3: a presentation item's mode on NDI `SP-program` (the CPU
//! canvas): filled or stretched, the picture covers the whole 1920×1080
//! canvas, so no pixel is a transparent bar (alpha 255 throughout), its
//! quadrants where its mode puts them; fitted, it keeps its bars as a song.

use sp_core::fit::Place;

use super::{H, W, fhd_output, luma_row, picture, quadrant, source, wire, wire_alpha};
use crate::playback::frame_buf::SharedFrame;
use crate::playback::program_bus::ProgramJob;

/// A `w`×`h` quadrant picture (50 | 200 above, 100 | 150 below) placed by
/// `place`, on NDI: its alpha plane and its NV12 read back.
fn on_ndi(w: usize, h: usize, place: Place) -> (Vec<u8>, SharedFrame) {
    let (backend, mut out) = fhd_output();
    let bytes = picture(w, h, w, |x, row| quadrant(w, h, x, row), (128, 128));
    let video = SharedFrame::placed(bytes, place);
    out.submit(ProgramJob::Source(source(w, h, w, &video)));
    (wire_alpha(&backend, &out), wire(&backend, &out))
}

/// The luma of the canvas's four quadrant probes: (100, 100), (1800, 100),
/// (100, 1000), (1800, 1000).
fn probes(nv12: &[u8]) -> [u8; 4] {
    [
        luma_row(nv12, 100)[100],
        luma_row(nv12, 100)[1800],
        luma_row(nv12, 1000)[100],
        luma_row(nv12, 1000)[1800],
    ]
}

/// A 4:3 item FILLED covers the canvas (its top and bottom cut off): no bar
/// on NDI, its quadrants across the whole width; a song's (the canvas's own
/// rule) and a fitted item's keep the bars at the sides.
#[test]
fn a_filled_4_by_3_item_reaches_ndi_with_no_bar() {
    let (alpha, nv12) = on_ndi(1440, 1080, Place::Fill);
    assert_eq!(alpha.len(), W * H);
    assert!(alpha.iter().all(|&a| a == 255), "no transparent bar");
    assert_eq!(probes(&nv12), [50, 200, 100, 150]);
    for place in [Place::Target, Place::Fit] {
        let (alpha, nv12) = on_ndi(1440, 1080, place);
        assert_eq!(alpha[540 * W + 100], 0, "{place:?}: the left bar");
        assert_eq!(luma_row(&nv12, 540)[100], 16, "{place:?}: black under it");
    }
}

/// A 9:16 item STRETCHED covers the canvas whole: no bar on NDI, its four
/// quadrants each a quarter of the canvas.
#[test]
fn a_stretched_9_by_16_item_reaches_ndi_with_no_bar() {
    let (alpha, nv12) = on_ndi(1080, 1920, Place::Stretch);
    assert!(alpha.iter().all(|&a| a == 255), "no transparent bar");
    assert_eq!(probes(&nv12), [50, 200, 100, 150]);
}

/// A 9:16 item FILLED covers the canvas too, its middle rows shown: its
/// top quadrants above the canvas's middle, its bottom ones below.
#[test]
fn a_filled_9_by_16_item_reaches_ndi_with_no_bar() {
    let (alpha, nv12) = on_ndi(1080, 1920, Place::Fill);
    assert!(alpha.iter().all(|&a| a == 255), "no transparent bar");
    assert_eq!(probes(&nv12), [50, 200, 100, 150]);
}

/// Fill and stretch told apart on NDI (review): a 9:16 item whose top 600
/// rows are a band of 240. Filled, the canvas shows only its rows ~656 to
/// 1263, so the band is nowhere (canvas row 100 is its top-left quadrant,
/// 50); stretched, its row 0 is the canvas's row 0 and the band covers the
/// canvas's top ~337 rows.
#[test]
fn a_filled_9_by_16_item_cuts_its_top_band_off_and_a_stretched_one_shows_it() {
    let (w, h) = (1080, 1920);
    let band = |x: usize, row: usize| {
        if row < 600 {
            240
        } else {
            quadrant(w, h, x, row)
        }
    };
    let ndi = |place: Place| {
        let (backend, mut out) = fhd_output();
        let video = SharedFrame::placed(picture(w, h, w, band, (128, 128)), place);
        out.submit(ProgramJob::Source(source(w, h, w, &video)));
        wire(&backend, &out)
    };
    let filled = ndi(Place::Fill);
    assert_eq!(luma_row(&filled, 0)[100], 50, "filled: no band at the top");
    assert_eq!(luma_row(&filled, 100)[100], 50);
    let stretched = ndi(Place::Stretch);
    assert_eq!(luma_row(&stretched, 100)[100], 240, "stretched: the band");
    assert_eq!(luma_row(&stretched, 100)[1800], 240);
}
