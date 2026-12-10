use super::fade_nv12;

/// Two luma rows of 4 (the extremes and two greys), one UV row.
const PICTURE: [u8; 12] = [16, 235, 126, 255, 0, 16, 100, 200, 128, 128, 240, 16];

fn faded(gain: f32) -> [u8; 12] {
    let mut p = PICTURE;
    fade_nv12(&mut p, 8, gain);
    p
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
    let mut p = [235_u8; 3];
    fade_nv12(&mut p, 8, 0.0);
    assert_eq!(p, [16; 3]);
}
