//! Tests for a composition's layers (#223 S1a; #239: in a given target;
//! #267: placed by the target's rule, MAX filling its width; #279 P2: a
//! side in a ring slot).

use std::time::Duration;

use sp_core::fit::{Fill, Place, Placement, aspect_fit, fill_width};

use super::{
    CANVAS_HEIGHT, CANVAS_WIDTH, Composition, FHD_FIT, FHD_HEIGHT, FHD_TARGET, FHD_WIDTH, Fit,
    Layer, MAX_FIT, MAX_TARGET, Side, Slot, Target,
};
use crate::picture::Nv12Picture;
use crate::ring::{FakeRing, GpuFrame};

fn nv12(id: u64, width: u32, height: u32) -> Nv12Picture<'static> {
    Nv12Picture {
        id,
        width,
        height,
        stride: width,
        data: &[],
        place: sp_core::fit::Place::Target,
        gain_q8: 256,
    }
}

/// An uploaded picture's side.
fn picture(id: u64, width: u32, height: u32) -> Side<'static> {
    Side::Cpu(nv12(id, width, height))
}

/// (slot, picture id, place, uv_rect, weight) of each layer, in draw order.
fn summary(layers: &[Layer<'_>]) -> Vec<(Slot, u64, Placement, [f32; 4], f32)> {
    layers
        .iter()
        .map(|l| (l.slot, l.side.id(), l.place, l.uv_rect, l.weight))
        .collect()
}

const FULL: Placement = Placement {
    w: 3840,
    h: 2160,
    off_x: 0,
    off_y: 0,
};

/// A 4:3 picture aspect-fitted into 3840×2160: columns 480..3360.
const PILLARBOX: Placement = Placement {
    w: 2880,
    h: 2160,
    off_x: 480,
    off_y: 0,
};

/// The whole picture.
const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// #267: a 4:3 picture filling a 16:9 target's width: scaled to 4/3 of the
/// target's height, the middle three quarters of its rows shown.
const CROP_4_3: [f32; 4] = [0.0, 0.125, 1.0, 0.875];

#[test]
fn the_canvas_is_fixed_at_3840_by_2160() {
    // The owner's rule (#223 revision 3): SP-program-MAX never changes size.
    assert_eq!((CANVAS_WIDTH, CANVAS_HEIGHT), (3840, 2160));
}

#[test]
fn the_black_has_no_layer() {
    assert!(Composition::Black.layers().is_empty());
}

#[test]
fn a_plain_picture_is_one_outgoing_layer_at_full_weight() {
    let layers = Composition::Picture(picture(7, 2560, 1440)).layers();
    assert_eq!(summary(&layers), [(Slot::Outgoing, 7, FULL, WHOLE, 1.0)]);
}

/// #267: MAX is the LED wall's feed: a 4:3 picture fills its whole width,
/// cropped top and bottom, never pillarboxed (Arena's Fill would carry the
/// bars onto the wall).
#[test]
fn a_4_by_3_picture_fills_max_s_whole_width() {
    let layers = Composition::Picture(picture(7, 1440, 1080)).layers();
    assert_eq!(summary(&layers), [(Slot::Outgoing, 7, FULL, CROP_4_3, 1.0)]);
    // The PP song's own size (`MO3ucp2mBnM`, 2880×2160).
    let layers = Composition::Picture(picture(9, 2880, 2160)).layers();
    assert_eq!(summary(&layers), [(Slot::Outgoing, 9, FULL, CROP_4_3, 1.0)]);
}

/// #388: a presentation photo's picture is placed WHOLE on every target:
/// its import no longer pads it to 16:9, so MAX pillarboxes a 4:3 photo as
/// it did (columns 480..3360, the whole picture), never filling its width;
/// in a fade with a song, each side keeps its own rule.
#[test]
fn a_whole_picture_is_aspect_fitted_on_every_target() {
    let photo = Side::Cpu(Nv12Picture {
        place: Place::Fit,
        ..nv12(7, 1440, 1080)
    });
    assert_eq!(
        (photo.place(), picture(7, 1440, 1080).place()),
        (Place::Fit, Place::Target)
    );
    let layers = Composition::Picture(photo).layers();
    assert_eq!(
        summary(&layers),
        [(Slot::Outgoing, 7, PILLARBOX, WHOLE, 1.0)]
    );
    let fhd = Composition::Picture(photo).layers_on(FHD_TARGET);
    let bars = aspect_fit(1440, 1080, FHD_WIDTH, FHD_HEIGHT);
    assert_eq!(summary(&fhd), [(Slot::Outgoing, 7, bars, WHOLE, 1.0)]);
    let fade = Composition::Fade {
        from: Some(picture(8, 1440, 1080)),
        to: Some(photo),
        weight_q8: 64,
    };
    assert_eq!(
        summary(&fade.layers()),
        [
            (Slot::Outgoing, 8, FULL, CROP_4_3, 0.75),
            (Slot::Incoming, 7, PILLARBOX, WHOLE, 0.25),
        ],
        "the song fills MAX's width, the photo is whole"
    );
}

#[test]
fn a_fade_draws_the_outgoing_side_first_at_one_minus_the_weight() {
    let layers = Composition::Fade {
        from: Some(picture(7, 2560, 1440)),
        to: Some(picture(8, 1440, 1080)),
        weight_q8: 64,
    }
    .layers();
    assert_eq!(
        summary(&layers),
        [
            (Slot::Outgoing, 7, FULL, WHOLE, 0.75),
            (Slot::Incoming, 8, FULL, CROP_4_3, 0.25),
        ]
    );
}

#[test]
fn a_side_of_weight_zero_is_not_drawn() {
    let fade = |weight_q8| Composition::Fade {
        from: Some(picture(7, 2560, 1440)),
        to: Some(picture(8, 1440, 1080)),
        weight_q8,
    };
    assert_eq!(
        summary(&fade(0).layers()),
        [(Slot::Outgoing, 7, FULL, WHOLE, 1.0)]
    );
    assert_eq!(
        summary(&fade(256).layers()),
        [(Slot::Incoming, 8, FULL, CROP_4_3, 1.0)]
    );
    // A weight past 256 is all of the incoming side.
    assert_eq!(
        summary(&fade(300).layers()),
        [(Slot::Incoming, 8, FULL, CROP_4_3, 1.0)]
    );
}

#[test]
fn a_missing_side_is_the_black() {
    let up_from_black = Composition::Fade {
        from: None,
        to: Some(picture(8, 1440, 1080)),
        weight_q8: 128,
    };
    assert_eq!(
        summary(&up_from_black.layers()),
        [(Slot::Incoming, 8, FULL, CROP_4_3, 0.5)]
    );
    let down_to_black = Composition::Fade {
        from: Some(picture(7, 2560, 1440)),
        to: None,
        weight_q8: 192,
    };
    assert_eq!(
        summary(&down_to_black.layers()),
        [(Slot::Outgoing, 7, FULL, WHOLE, 0.25)]
    );
}

/// #239: `SP-program`'s 1920×1080 target, filled by a 16:9 picture.
const FHD_FULL: Placement = Placement {
    w: 1920,
    h: 1080,
    off_x: 0,
    off_y: 0,
};

/// A 4:3 picture in the 1920×1080 target: columns 240..1680.
const FHD_PILLARBOX: Placement = Placement {
    w: 1440,
    h: 1080,
    off_x: 240,
    off_y: 0,
};

#[test]
fn the_fhd_target_is_fixed_at_1920_by_1080() {
    // #239: the SP-program Spout sender carries the NDI SP-program's canvas.
    assert_eq!((FHD_WIDTH, FHD_HEIGHT), (1920, 1080));
}

#[test]
fn layers_in_place_each_picture_in_the_given_target() {
    let plain = Composition::Picture(picture(7, 2560, 1440));
    assert_eq!(
        summary(&plain.layers_in(FHD_WIDTH, FHD_HEIGHT, FHD_FIT)),
        [(Slot::Outgoing, 7, FHD_FULL, WHOLE, 1.0)]
    );
    // 21:9 in 1920×1080: 810 rows, centred on even rows 134..944.
    let wide = Composition::Picture(picture(9, 2560, 1080));
    let letterbox = Placement {
        w: 1920,
        h: 810,
        off_x: 0,
        off_y: 134,
    };
    assert_eq!(
        summary(&wide.layers_in(FHD_WIDTH, FHD_HEIGHT, FHD_FIT)),
        [(Slot::Outgoing, 9, letterbox, WHOLE, 1.0)]
    );
    // A target taller than wide: the width binds, the rows are centred
    // (253 rows floored to even, 274 = (800 − 252) / 2). Wider than its
    // target, the picture is placed alike by both rules.
    let tall = Placement {
        w: 600,
        h: 252,
        off_x: 0,
        off_y: 274,
    };
    for fit in [Fit::Aspect, Fit::FillWidth] {
        assert_eq!(
            summary(&wide.layers_in(600, 800, fit)),
            [(Slot::Outgoing, 9, tall, WHOLE, 1.0)],
            "{fit:?}"
        );
    }
}

/// #267: the `SP-program` sender carries the NDI `SP-program`'s picture, so
/// a 4:3 picture keeps its bars there while MAX fills its width with it.
#[test]
fn the_fhd_target_keeps_the_bars_max_fills_the_width() {
    let narrow = Composition::Picture(picture(8, 1440, 1080));
    assert_eq!(
        summary(&narrow.layers_in(FHD_WIDTH, FHD_HEIGHT, FHD_FIT)),
        [(Slot::Outgoing, 8, FHD_PILLARBOX, WHOLE, 1.0)]
    );
    assert_eq!(
        summary(&narrow.layers()),
        [(Slot::Outgoing, 8, FULL, CROP_4_3, 1.0)]
    );
    // The fill rule in the 1920×1080 target: the same crop, FHD's place.
    assert_eq!(
        summary(&narrow.layers_in(FHD_WIDTH, FHD_HEIGHT, Fit::FillWidth)),
        [(Slot::Outgoing, 8, FHD_FULL, CROP_4_3, 1.0)]
    );
    // And the aspect rule in MAX's canvas: the pillarbox MAX no longer has.
    assert_eq!(
        summary(&narrow.layers_in(CANVAS_WIDTH, CANVAS_HEIGHT, Fit::Aspect)),
        [(Slot::Outgoing, 8, PILLARBOX, WHOLE, 1.0)]
    );
}

#[test]
fn a_fade_in_the_fhd_target_has_maxs_weights_and_fhds_places() {
    let fade = Composition::Fade {
        from: Some(picture(7, 2560, 1440)),
        to: Some(picture(8, 1440, 1080)),
        weight_q8: 64,
    };
    assert_eq!(
        summary(&fade.layers_in(FHD_WIDTH, FHD_HEIGHT, FHD_FIT)),
        [
            (Slot::Outgoing, 7, FHD_FULL, WHOLE, 0.75),
            (Slot::Incoming, 8, FHD_PILLARBOX, WHOLE, 0.25),
        ]
    );
    assert!(
        Composition::Black
            .layers_in(FHD_WIDTH, FHD_HEIGHT, FHD_FIT)
            .is_empty(),
        "the black has no layer in any target"
    );
}

/// `layers()` is MAX's canvas by MAX's rule: a fade from a 21:9 picture
/// (wider: its letterbox, rows 270..1890) to a 4:3 one (narrower: the whole
/// width, cropped), each side placed by the rule.
#[test]
fn layers_is_layers_in_the_max_canvas() {
    let fade = Composition::Fade {
        from: Some(picture(7, 2560, 1080)),
        to: Some(picture(8, 1440, 1080)),
        weight_q8: 100,
    };
    assert_eq!(
        summary(&fade.layers()),
        summary(&fade.layers_in(CANVAS_WIDTH, CANVAS_HEIGHT, MAX_FIT))
    );
    assert_eq!(
        summary(&fade.layers()),
        [
            (
                Slot::Outgoing,
                7,
                Placement {
                    w: 3840,
                    h: 1620,
                    off_x: 0,
                    off_y: 270,
                },
                WHOLE,
                156.0 / 256.0
            ),
            (Slot::Incoming, 8, FULL, CROP_4_3, 100.0 / 256.0),
        ]
    );
}

/// A portrait (9:16) picture in MAX: the whole width, 2332 of its 6826
/// scaled rows cut off the top (`sp_core::fit::fill_width`).
#[test]
fn a_portrait_picture_fills_max_s_width_showing_its_middle() {
    let layers = Composition::Picture(picture(5, 1080, 1920)).layers();
    let crop = [0.0, 0.341_634_93, 1.0, 0.658_072_05];
    assert_eq!(summary(&layers), [(Slot::Outgoing, 5, FULL, crop, 1.0)]);
}

#[test]
fn each_rule_places_by_its_sp_core_function() {
    for (w, h) in [(1440, 1080), (2560, 1080), (1080, 1920), (2560, 1440)] {
        assert_eq!(
            Fit::Aspect.place(w, h, CANVAS_WIDTH, CANVAS_HEIGHT),
            Fill::whole(aspect_fit(w, h, CANVAS_WIDTH, CANVAS_HEIGHT)),
            "{w}x{h}"
        );
        assert_eq!(
            Fit::FillWidth.place(w, h, CANVAS_WIDTH, CANVAS_HEIGHT),
            fill_width(w, h, CANVAS_WIDTH, CANVAS_HEIGHT),
            "{w}x{h}"
        );
    }
}

#[test]
fn each_slot_has_its_own_texture_index() {
    assert_eq!(Slot::Outgoing.index(), 0);
    assert_eq!(Slot::Incoming.index(), 1);
}

/// #251 step 2: each target is its size and its rule, named once.
#[test]
fn the_two_targets_are_max_s_canvas_and_sp_program_s() {
    assert_eq!(
        (MAX_TARGET.width, MAX_TARGET.height, MAX_TARGET.fit),
        (3840, 2160, MAX_FIT)
    );
    assert_eq!(
        (FHD_TARGET.width, FHD_TARGET.height, FHD_TARGET.fit),
        (1920, 1080, FHD_FIT)
    );
}

/// (slot, picture id) of each side one compose draws.
fn uploads(composition: &Composition<'_>) -> Vec<(Slot, u64)> {
    composition
        .pictures()
        .iter()
        .map(|(slot, side)| (*slot, side.id()))
        .collect()
}

/// (slot, picture id) of each layer a target draws.
fn sampled(layers: &[Layer<'_>]) -> Vec<(Slot, u64)> {
    layers.iter().map(|l| (l.slot, l.side.id())).collect()
}

/// #251 step 2: ONE compose uploads `pictures()`, and EVERY target's
/// layers sample exactly those (the same slots, the same pictures): MAX and
/// the FHD program are drawn from one upload.
#[test]
fn every_target_draws_the_pictures_one_compose_uploads() {
    let fade = |weight_q8| Composition::Fade {
        from: Some(picture(7, 2560, 1440)),
        to: Some(picture(8, 1440, 1080)),
        weight_q8,
    };
    let cases = [
        (Composition::Black, vec![]),
        (
            Composition::Picture(picture(5, 1280, 720)),
            vec![(Slot::Outgoing, 5)],
        ),
        (fade(64), vec![(Slot::Outgoing, 7), (Slot::Incoming, 8)]),
        (fade(0), vec![(Slot::Outgoing, 7)]),
        (fade(256), vec![(Slot::Incoming, 8)]),
        (
            Composition::Fade {
                from: None,
                to: Some(picture(8, 1440, 1080)),
                weight_q8: 128,
            },
            vec![(Slot::Incoming, 8)],
        ),
    ];
    for (composition, want) in cases {
        assert_eq!(uploads(&composition), want, "{composition:?}");
        for target in [MAX_TARGET, FHD_TARGET] {
            assert_eq!(
                sampled(&composition.layers_on(target)),
                want,
                "{composition:?} on {target:?}"
            );
        }
    }
}

/// #251 step 2: one composition, both targets: the same weights, each
/// side placed by its target's rule (MAX fills the width, the FHD program
/// keeps its bars).
#[test]
fn one_composition_is_placed_on_each_target_by_its_rule() {
    let fade = Composition::Fade {
        from: Some(picture(7, 2560, 1440)),
        to: Some(picture(8, 1440, 1080)),
        weight_q8: 64,
    };
    assert_eq!(
        summary(&fade.layers_on(MAX_TARGET)),
        [
            (Slot::Outgoing, 7, FULL, WHOLE, 0.75),
            (Slot::Incoming, 8, FULL, CROP_4_3, 0.25),
        ]
    );
    assert_eq!(
        summary(&fade.layers_on(FHD_TARGET)),
        [
            (Slot::Outgoing, 7, FHD_FULL, WHOLE, 0.75),
            (Slot::Incoming, 8, FHD_PILLARBOX, WHOLE, 0.25),
        ]
    );
    assert_eq!(
        summary(&fade.layers()),
        summary(&fade.layers_on(MAX_TARGET)),
        "layers() is MAX's target"
    );
    let small = Target {
        width: 640,
        height: 480,
        fit: Fit::FillWidth,
    };
    assert_eq!(
        summary(&fade.layers_on(small)),
        summary(&fade.layers_in(640, 480, Fit::FillWidth)),
        "any target: its own size and rule"
    );
}

/// #388 review: a picture faded over black on its own (an item's fade,
/// `Nv12Picture::gain_q8`, its bytes already darkened) is that much black
/// over the WHOLE target: the clear takes weight × (1 − g), its quad adds
/// only weight × g as alpha, its colour weight is unchanged. So at gain 1/4
/// a pillarboxed photo's bars read alpha 3/4 (opaque black coming in), its
/// picture alpha 1; at gain 0 the frame is the opaque black; unfaded, the
/// bars are transparent as before.
#[test]
fn a_faded_picture_s_black_covers_the_whole_target() {
    let faded = |gain_q8| {
        Side::Cpu(Nv12Picture {
            place: Place::Fit,
            gain_q8,
            ..nv12(7, 1440, 1080)
        })
    };
    assert_eq!(faded(64).gain_q8(), 64);
    assert_eq!(faded(300).gain_q8(), 256, "capped at no fade");
    for (gain, clear, alpha) in [(256, 0.0, 1.0), (64, 0.75, 0.25), (0, 1.0, 0.0)] {
        let composition = Composition::Picture(faded(gain));
        assert_eq!(composition.clear_alpha(), clear, "gain {gain}");
        let layers = composition.layers();
        assert_eq!(
            layers
                .iter()
                .map(|l| (l.weight, l.alpha))
                .collect::<Vec<_>>(),
            [(1.0, alpha)],
            "gain {gain}"
        );
    }
    // A fade from a song into a photo at 1/2 of its own fade: the song's
    // 3/4 is all picture, the photo's 1/4 half black. Where both cover:
    // 1/8 + 3/4 + 1/8 = 1; the photo's bars: 1/8 + 3/4.
    let fade = Composition::Fade {
        from: Some(picture(8, 1920, 1080)),
        to: Some(faded(128)),
        weight_q8: 64,
    };
    assert_eq!(fade.clear_alpha(), 0.125);
    let layers = fade.layers();
    assert_eq!(
        layers
            .iter()
            .map(|l| (l.weight, l.alpha))
            .collect::<Vec<_>>(),
        [(0.75, 0.75), (0.25, 0.125)]
    );
}

/// #279 P2: a ring frame of `width`×`height` in a fake ring.
fn ring_frame(ring: &FakeRing, width: u32, height: u32) -> GpuFrame {
    ring.frame(width, height, Duration::ZERO)
        .unwrap_or_else(|e| panic!("a free slot: {e}"))
}

/// #279 P2: a side reads its picture's id and size from an uploaded
/// picture or a ring frame, and its texture's size: a ring slot's even
/// sides.
#[test]
fn a_side_is_an_uploaded_picture_or_a_ring_frame() {
    let cpu = picture(7, 1919, 1079);
    assert_eq!(
        (cpu.id(), cpu.width(), cpu.height(), cpu.texture_size()),
        (7, 1919, 1079, (1919, 1079))
    );
    assert_eq!(cpu.cpu().map(|p| p.id), Some(7));
    assert!(cpu.gpu().is_none());
    let ring = FakeRing::new(1);
    let frame = ring_frame(&ring, 1919, 1079);
    let gpu = Side::from(&frame);
    assert_eq!(
        (gpu.id(), gpu.width(), gpu.height(), gpu.texture_size()),
        (frame.id(), 1919, 1079, (1920, 1080))
    );
    assert!(gpu.cpu().is_none());
    assert!(gpu.gpu().is_some_and(|f| f.ptr_eq(&frame)));
    assert!(matches!(Side::from(nv12(9, 2, 2)), Side::Cpu(p) if p.id == 9));
}

/// #388 review: a photo decoded GPU-resident is a
/// ring frame placed whole (`GpuFrame::into_placed`): MAX pillarboxes it as
/// it does the CPU picture of the same photo, never filling its width; an
/// unmarked ring frame keeps MAX's fill (#267). The mark is the frame's
/// clone: the same slot and id.
#[test]
fn a_ring_frame_marked_whole_is_aspect_fitted_on_every_target() {
    let ring = FakeRing::new(1);
    let frame = ring_frame(&ring, 1440, 1080);
    let photo = frame.clone().into_placed(Place::Fit);
    assert_eq!((photo.place(), frame.place()), (Place::Fit, Place::Target));
    assert!(photo.ptr_eq(&frame) && photo.id() == frame.id());
    assert_eq!(Side::Gpu(&photo).place(), Place::Fit);
    assert_eq!(Side::Gpu(&frame).place(), Place::Target);
    let id = frame.id();
    let layers = Composition::Picture(Side::Gpu(&photo)).layers();
    assert_eq!(
        summary(&layers),
        [(Slot::Outgoing, id, PILLARBOX, WHOLE, 1.0)]
    );
    let fhd = Composition::Picture(Side::Gpu(&photo)).layers_on(FHD_TARGET);
    let bars = aspect_fit(1440, 1080, FHD_WIDTH, FHD_HEIGHT);
    assert_eq!(summary(&fhd), [(Slot::Outgoing, id, bars, WHOLE, 1.0)]);
    let song = Composition::Picture(Side::Gpu(&frame)).layers();
    assert_eq!(summary(&song), [(Slot::Outgoing, id, FULL, CROP_4_3, 1.0)]);
}

/// #279 P5: a ring frame faded over black (`GpuFrame::into_faded`): its
/// slot stays as the decoder wrote it, so its quad's colour is weighted by
/// the gain too, like its alpha; the rest is black over the whole target, as
/// for a CPU picture. At 0 the opaque black, at 256 as an unfaded frame.
#[test]
fn a_faded_ring_frame_is_weighted_by_its_gain() {
    let ring = FakeRing::new(1);
    let frame = ring_frame(&ring, 1440, 1080);
    let seen = |composition: &Composition<'_>| -> (f32, Vec<(f32, f32)>) {
        let layers = composition.layers();
        (
            composition.clear_alpha(),
            layers.iter().map(|l| (l.weight, l.alpha)).collect(),
        )
    };
    assert_eq!(Side::Gpu(&frame).gain_q8(), 256);
    for (gain, clear, part) in [(256, 0.0, 1.0), (64, 0.75, 0.25), (0, 1.0, 0.0)] {
        let faded = frame.clone().into_faded(gain);
        let side = Side::Gpu(&faded);
        assert_eq!(side.gain_q8(), gain);
        assert_eq!(
            seen(&Composition::Picture(side)),
            (clear, vec![(part, part)]),
            "gain {gain}"
        );
        // A crossfade of an unfaded song (3/4) into it (1/4).
        let fade = Composition::Fade {
            from: Some(picture(8, 1920, 1080)),
            to: Some(side),
            weight_q8: 64,
        };
        assert_eq!(
            seen(&fade),
            (0.25 * clear, vec![(0.75, 0.75), (0.25 * part, 0.25 * part)]),
            "gain {gain}, crossfaded"
        );
    }
}

/// #279 P2: a ring frame is placed by the target's rule like any picture,
/// and its quad samples its own texels of the slot's even texture.
#[test]
fn a_ring_frame_is_placed_by_the_rule_and_sampled_inside_its_slot() {
    let ring = FakeRing::new(1);
    let frame = ring_frame(&ring, 1919, 1079);
    let layers = Composition::Picture(Side::Gpu(&frame)).layers_on(FHD_TARGET);
    let place = FHD_FIT.place(1919, 1079, FHD_WIDTH, FHD_HEIGHT).place;
    let (su, sv) = (1919.0_f32 / 1920.0, 1079.0_f32 / 1080.0);
    assert_eq!(
        summary(&layers),
        [(Slot::Outgoing, frame.id(), place, [0.0, 0.0, su, sv], 1.0)]
    );
    // An even frame's slot is its own size: exactly the picture's crop.
    let even = FakeRing::new(1);
    let frame = ring_frame(&even, 1440, 1080);
    let layers = Composition::Picture(Side::Gpu(&frame)).layers();
    assert_eq!(
        summary(&layers),
        [(Slot::Outgoing, frame.id(), FULL, CROP_4_3, 1.0)]
    );
}

/// #279 P2: one compose uploads only the CPU pictures and opens each ring
/// slot once, in draw order; a side not drawn (weight 0) neither.
#[test]
fn a_compose_uploads_its_cpu_pictures_and_opens_each_ring_slot_once() {
    let ring = FakeRing::new(2);
    let (a, b) = (ring_frame(&ring, 1920, 1080), ring_frame(&ring, 1280, 720));
    let uploaded = |c: &Composition<'_>| -> Vec<(Slot, u64)> {
        c.uploads().iter().map(|(slot, p)| (*slot, p.id)).collect()
    };
    let opened = |c: &Composition<'_>| -> Vec<u64> { c.frames().iter().map(|f| f.id()).collect() };
    let mixed = Composition::Fade {
        from: Some(picture(7, 2560, 1440)),
        to: Some(Side::Gpu(&a)),
        weight_q8: 64,
    };
    assert_eq!(uploaded(&mixed), [(Slot::Outgoing, 7)]);
    assert_eq!(opened(&mixed), [a.id()]);
    assert_eq!(
        uploads(&mixed),
        [(Slot::Outgoing, 7), (Slot::Incoming, a.id())],
        "pictures() lists every drawn side"
    );
    let two = Composition::Fade {
        from: Some(Side::Gpu(&b)),
        to: Some(Side::Gpu(&a)),
        weight_q8: 128,
    };
    assert_eq!(opened(&two), [b.id(), a.id()]);
    assert!(uploaded(&two).is_empty());
    let a_clone = a.clone();
    let same = Composition::Fade {
        from: Some(Side::Gpu(&a)),
        to: Some(Side::Gpu(&a_clone)),
        weight_q8: 128,
    };
    assert_eq!(opened(&same), [a.id()], "one slot, opened and held once");
    let not_drawn = Composition::Fade {
        from: Some(picture(7, 2560, 1440)),
        to: Some(Side::Gpu(&a)),
        weight_q8: 0,
    };
    assert!(opened(&not_drawn).is_empty());
    assert!(opened(&Composition::Black).is_empty());
    assert!(uploaded(&Composition::Black).is_empty());
}

/// #279 P3a review round 1: the CPU pictures a compose draws, counted with
/// no allocation, are `uploads()`'s.
#[test]
fn cpu_sides_counts_the_cpu_pictures_it_draws() {
    let ring = FakeRing::new(2);
    let a = ring_frame(&ring, 1920, 1080);
    let cases = [
        Composition::Black,
        Composition::Picture(picture(1, 1920, 1080)),
        Composition::Picture(Side::Gpu(&a)),
        Composition::Fade {
            from: Some(picture(1, 1920, 1080)),
            to: Some(picture(2, 1280, 720)),
            weight_q8: 128,
        },
        Composition::Fade {
            from: Some(picture(1, 1920, 1080)),
            to: Some(Side::Gpu(&a)),
            weight_q8: 64,
        },
        Composition::Fade {
            from: Some(picture(1, 1920, 1080)),
            to: Some(picture(2, 1280, 720)),
            weight_q8: 0,
        },
        Composition::Fade {
            from: None,
            to: Some(picture(2, 1280, 720)),
            weight_q8: 256,
        },
    ];
    let counted: Vec<usize> = cases.iter().map(Composition::cpu_sides).collect();
    assert_eq!(counted, [0, 1, 0, 2, 1, 1, 1]);
    for c in &cases {
        assert_eq!(c.cpu_sides(), c.uploads().len());
    }
}

/// #388: the targets are cleared to the weight of the composition's black
/// (opaque: a standby, Blank, a fade to or from it); a picture's bars are
/// transparent.
#[test]
fn the_clear_alpha_is_the_weight_of_the_black() {
    assert_eq!(Composition::Black.clear_alpha(), 1.0, "the black is opaque");
    let plain = Composition::Picture(picture(7, 1440, 1080));
    assert_eq!(plain.clear_alpha(), 0.0, "a picture's bars are transparent");
    let fade = |from: bool, to: bool, weight_q8| Composition::Fade {
        from: from.then(|| picture(1, 1440, 1080)),
        to: to.then(|| picture(2, 1920, 1080)),
        weight_q8,
    };
    assert_eq!(fade(true, true, 64).clear_alpha(), 0.0, "two pictures");
    assert_eq!(fade(true, false, 64).clear_alpha(), 0.25, "to the black");
    assert_eq!(fade(false, true, 64).clear_alpha(), 0.75, "from the black");
    assert_eq!(fade(false, false, 64).clear_alpha(), 1.0, "black to black");
    // The weight is capped at all-`to`, as the layers cap it.
    assert_eq!(fade(true, false, 300).clear_alpha(), 1.0, "all black");
    assert_eq!(fade(false, true, 300).clear_alpha(), 0.0, "all picture");
    assert_eq!(fade(false, true, 0).clear_alpha(), 1.0, "all black");
}

#[path = "composition_tests_place.rs"]
mod place;
