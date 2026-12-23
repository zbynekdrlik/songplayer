//! Tests of the operator's picture of a page (#415).

use super::*;

/// `width`×`height` of one colour.
fn plain(width: u32, height: u32, [y, cb, cr]: [u8; 3]) -> Nv12 {
    let points = (width * height) as usize;
    let mut bytes = vec![y; points];
    bytes.extend([cb, cr].repeat(points / 4));
    Nv12 {
        width,
        height,
        bytes,
    }
}

fn near(got: &[u8], want: [u8; 3]) -> bool {
    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2)
}

#[test]
fn the_colours_are_the_pages() {
    for (yuv, rgb) in [
        ([235, 128, 128], [255, 255, 255]),
        ([16, 128, 128], [0, 0, 0]),
        ([63, 102, 240], [255, 0, 0]),
        ([173, 42, 26], [0, 255, 0]),
        ([32, 240, 118], [0, 0, 255]),
    ] {
        let (w, h, out) = small(&plain(8, 4, yuv), 1_280).unwrap();
        assert_eq!((w, h, out.len()), (8, 4, 96));
        assert!(near(&out[..3], rgb), "{rgb:?}: {:?}", &out[..3]);
        assert!(near(&out[93..], rgb), "{rgb:?}: {:?}", &out[93..]);
    }
}

#[test]
fn each_colour_stays_where_it_is() {
    // Four fields: red, green / blue, white.
    let fields = [
        [63, 102, 240],
        [173, 42, 26],
        [32, 240, 118],
        [235, 128, 128],
    ];
    let (w, h) = (32, 16);
    let field = |x: usize, y: usize| fields[usize::from(y >= h / 2) * 2 + usize::from(x >= w / 2)];
    let mut bytes: Vec<u8> = (0..w * h).map(|i| field(i % w, i / w)[0]).collect();
    for i in 0..w * h / 4 {
        let [_, cb, cr] = field(i % (w / 2) * 2, i / (w / 2) * 2);
        bytes.extend([cb, cr]);
    }
    let picture = Nv12 {
        width: 32,
        height: 16,
        bytes,
    };
    for max_width in [32, 16] {
        let (ow, oh, rgb) = small(&picture, max_width).unwrap();
        let (ow, oh) = (usize::from(ow), usize::from(oh));
        for y in 0..oh {
            for x in 0..ow {
                let (right, below) = (x >= ow / 2, y >= oh / 2);
                let want = match (right, below) {
                    (false, false) => [255, 0, 0],
                    (true, false) => [0, 255, 0],
                    (false, true) => [0, 0, 255],
                    (true, true) => [255; 3],
                };
                let at = (y * ow + x) * 3;
                assert!(
                    near(&rgb[at..at + 3], want),
                    "{x},{y}: {:?}",
                    &rgb[at..at + 3]
                );
            }
        }
    }
}

#[test]
fn a_smaller_picture_is_smoothed_and_keeps_its_shape() {
    // Stripes one point wide: half the size is grey, not one of the two.
    let mut stripes = plain(16, 8, [16, 128, 128]);
    for (i, y) in stripes.bytes[..128].iter_mut().enumerate() {
        *y = if i % 2 == 0 { 235 } else { 16 };
    }
    let (w, h, out) = small(&stripes, 8).unwrap();
    assert_eq!((w, h), (8, 4));
    assert!(out.iter().all(|v| v.abs_diff(128) <= 2), "{out:?}");
    // At its own size nothing is smoothed.
    let (.., same) = small(&stripes, 16).unwrap();
    assert!(near(&same[..3], [255; 3]) && near(&same[3..6], [0; 3]));
    // Slido's strip.
    let strip = small(&plain(1_920, 700, [90, 128, 128]), LAN.max_width).unwrap();
    assert_eq!((strip.0, strip.1), (1_280, 467));
    assert!(small(&plain(16, 8, [0; 3]), 0).is_none());
    let mut short = plain(16, 8, [0; 3]);
    short.bytes.pop();
    assert!(small(&short, 8).is_none());
}

#[test]
fn a_place_lies_between_its_two_lines() {
    assert_eq!(between(0, 4, 4), (0, 1, 0));
    assert_eq!(between(3, 4, 4), (3, 3, 0));
    assert_eq!(between(0, 2, 4), (0, 1, 128));
    assert_eq!(between(1, 2, 4), (2, 3, 128));
    // 1.5 to 1: the middle of the second one is at 1.75 lines.
    assert_eq!(between(1, 2, 3), (1, 2, 192));
}

#[test]
fn the_jpeg_is_one() {
    let packed = jpeg(&plain(64, 32, [90, 128, 128]), TUNNEL).unwrap();
    assert_eq!(packed[..2], [0xFF, 0xD8]);
    assert_eq!(packed[packed.len() - 2..], [0xFF, 0xD9]);
}
