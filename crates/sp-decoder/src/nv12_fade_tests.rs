use super::{fade_nv12_into, fade_weight};

/// Two luma rows of 4 (the extremes and two greys), one UV row.
const PICTURE: [u8; 12] = [16, 235, 126, 255, 0, 16, 100, 200, 128, 128, 240, 16];

fn faded(gain: f32) -> Vec<u8> {
    let mut out = vec![7; 3]; // a used buffer
    fade_nv12_into(&PICTURE, 8, gain, &mut out);
    out
}

#[test]
fn gain_1_is_the_picture_and_gain_0_is_black() {
    assert_eq!(faded(1.0), PICTURE);
    assert_eq!(faded(7.0), PICTURE);
    let black = [16, 16, 16, 16, 16, 16, 16, 16, 128, 128, 128, 128];
    assert_eq!(faded(0.0), black);
    assert_eq!(faded(-1.0), black);
}

#[test]
fn a_fade_scales_luma_to_16_and_chroma_to_128_rounded() {
    // Half: (v + black) / 2, a half rounded up.
    assert_eq!(
        faded(0.5),
        [16, 126, 71, 136, 8, 16, 58, 108, 128, 128, 184, 72]
    );
    // 64 / 256: 235 → 16 + 219 / 4 = 70.75, 240 → 128 + 28.
    let quarter = faded(0.25);
    assert_eq!((quarter[1], quarter[10], quarter[11]), (71, 156, 100));
}

#[test]
fn a_buffer_shorter_than_its_luma_is_all_luma() {
    let mut out = Vec::new();
    fade_nv12_into(&[235; 3], 8, 0.0, &mut out);
    assert_eq!(out, [16; 3]);
}

/// #388 review: the weight a picture is faded at, which the faded picture
/// carries (its outputs' alpha): rounded, capped to 0..=256.
#[test]
fn the_fade_weight_is_the_gain_in_256ths_rounded() {
    assert_eq!(fade_weight(1.0), 256);
    assert_eq!(fade_weight(7.0), 256);
    assert_eq!(fade_weight(0.5), 128);
    assert_eq!(fade_weight(0.25), 64);
    assert_eq!(fade_weight(0.3), 77, "76.8 rounded");
    assert_eq!(fade_weight(0.0), 0);
    assert_eq!(fade_weight(-1.0), 0);
}
