//! #392 gap 3: a presentation item's placement mode ([`Place`]) places its
//! picture on EVERY target alike, whatever the target's own rule: `Fill`
//! covers the target, the overflow cut off through the quad's texture
//! coordinates (both axes), `Stretch` covers it whole, `Fit` keeps the whole
//! picture; a song ([`Place::Target`]) keeps each target's rule.

use sp_core::fit::{Place, Placement, aspect_fit};

use super::{FULL, PILLARBOX, WHOLE, nv12, ring_frame, summary};
use crate::composition::{Composition, FHD_HEIGHT, FHD_TARGET, FHD_WIDTH, Side, Slot};
use crate::picture::Nv12Picture;
use crate::ring::FakeRing;

/// The whole 1920×1080 FHD target.
const FHD_FULL: Placement = Placement {
    w: FHD_WIDTH,
    h: FHD_HEIGHT,
    off_x: 0,
    off_y: 0,
};

/// A picture of `width`×`height` placed by `place`.
fn item(id: u64, width: u32, height: u32, place: Place) -> Side<'static> {
    Side::Cpu(Nv12Picture {
        place,
        ..nv12(id, width, height)
    })
}

/// A 4:3 item filled covers both targets, its top and bottom eighths cut off
/// (2880 rows on MAX, 1440 on FHD); it never keeps FHD's bars.
#[test]
fn a_filled_4_by_3_item_covers_every_target_cut_top_and_bottom() {
    let filled = Composition::Picture(item(7, 1440, 1080, Place::Fill));
    let cut = [0.0, 0.125, 1.0, 0.875];
    assert_eq!(
        summary(&filled.layers()),
        [(Slot::Outgoing, 7, FULL, cut, 1.0)]
    );
    let fhd = filled.layers_on(FHD_TARGET);
    assert_eq!(summary(&fhd), [(Slot::Outgoing, 7, FHD_FULL, cut, 1.0)]);
}

/// A 21:9 item filled covers both targets by its height, its sides cut off
/// as much left as right (5120 columns on MAX, 2560 on FHD, the middle
/// three quarters shown): the texture's u crops too, not only v.
#[test]
fn a_filled_21_by_9_item_is_cut_left_and_right() {
    let filled = Composition::Picture(item(3, 2560, 1080, Place::Fill));
    let cut = [0.125, 0.0, 0.875, 1.0];
    assert_eq!(
        summary(&filled.layers()),
        [(Slot::Outgoing, 3, FULL, cut, 1.0)]
    );
    let fhd = filled.layers_on(FHD_TARGET);
    assert_eq!(summary(&fhd), [(Slot::Outgoing, 3, FHD_FULL, cut, 1.0)]);
}

/// A portrait item filled on FHD: 3412 scaled rows, 1166 cut off its top.
#[test]
fn a_filled_portrait_item_shows_its_middle_rows() {
    let filled = Composition::Picture(item(4, 1080, 1920, Place::Fill));
    let v = |row: u32| (f64::from(row) / 3412.0) as f32;
    let cut = [0.0, v(1166), 1.0, v(1166 + 1080)];
    let fhd = filled.layers_on(FHD_TARGET);
    assert_eq!(summary(&fhd), [(Slot::Outgoing, 4, FHD_FULL, cut, 1.0)]);
}

/// A stretched item covers each target whole, the whole picture shown (its
/// aspect not kept): a 9:16 picture over 16:9.
#[test]
fn a_stretched_item_covers_every_target_whole() {
    let stretched = Composition::Picture(item(5, 1080, 1920, Place::Stretch));
    assert_eq!(
        summary(&stretched.layers()),
        [(Slot::Outgoing, 5, FULL, WHOLE, 1.0)]
    );
    let fhd = stretched.layers_on(FHD_TARGET);
    assert_eq!(summary(&fhd), [(Slot::Outgoing, 5, FHD_FULL, WHOLE, 1.0)]);
}

/// A fitted item keeps its whole picture on every target (#388's photo
/// rule): a 4:3 one pillarboxed on MAX, never MAX's fill of its width; a
/// 21:9 one letterboxed, as MAX's own rule places it too.
#[test]
fn a_fitted_item_keeps_its_whole_picture_on_every_target() {
    let fitted = Composition::Picture(item(6, 1440, 1080, Place::Fit));
    assert_eq!(
        summary(&fitted.layers()),
        [(Slot::Outgoing, 6, PILLARBOX, WHOLE, 1.0)]
    );
    let wide = Composition::Picture(item(8, 2560, 1080, Place::Fit));
    let letterbox = aspect_fit(2560, 1080, 3840, 2160);
    assert_eq!(
        summary(&wide.layers()),
        [(Slot::Outgoing, 8, letterbox, WHOLE, 1.0)]
    );
}

/// In a fade each side is placed by its own mode: a song's 4:3 picture by
/// FHD's bars, the incoming item filled.
#[test]
fn each_side_of_a_fade_is_placed_by_its_own_mode() {
    let fade = Composition::Fade {
        from: Some(item(1, 1440, 1080, Place::Target)),
        to: Some(item(2, 1440, 1080, Place::Fill)),
        weight_q8: 64,
    };
    let bars = aspect_fit(1440, 1080, FHD_WIDTH, FHD_HEIGHT);
    assert_eq!(
        summary(&fade.layers_on(FHD_TARGET)),
        [
            (Slot::Outgoing, 1, bars, WHOLE, 0.75),
            (Slot::Incoming, 2, FHD_FULL, [0.0, 0.125, 1.0, 0.875], 0.25),
        ]
    );
}

/// A ring frame carries the item's mode as a CPU picture does: a filled
/// 21:9 frame is cut left and right on MAX, an unplaced one keeps MAX's
/// rule (its width filled: a 21:9 picture letterboxed).
#[test]
fn a_ring_frame_is_placed_by_its_item_s_mode() {
    let ring = FakeRing::new(1);
    let frame = ring_frame(&ring, 2560, 1080);
    let filled = frame.clone().into_placed(Place::Fill);
    let id = frame.id();
    let layers = Composition::Picture(Side::Gpu(&filled)).layers();
    assert_eq!(
        summary(&layers),
        [(Slot::Outgoing, id, FULL, [0.125, 0.0, 0.875, 1.0], 1.0)]
    );
    let song = Composition::Picture(Side::Gpu(&frame)).layers();
    let letterbox = aspect_fit(2560, 1080, 3840, 2160);
    assert_eq!(
        summary(&song),
        [(Slot::Outgoing, id, letterbox, WHOLE, 1.0)]
    );
}
