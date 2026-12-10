use super::{aperture_size, visible_nv12};

/// A 6-wide stride, 4 luma rows (bytes 10 + row·6 + col), then 2 chroma
/// rows (bytes 100 + row·6 + col).
fn surface() -> Vec<u8> {
    let mut s = Vec::new();
    for row in 0..4u8 {
        for col in 0..6u8 {
            s.push(10 + row * 6 + col);
        }
    }
    for row in 0..2u8 {
        for col in 0..6u8 {
            s.push(100 + row * 6 + col);
        }
    }
    s
}

#[test]
fn the_visible_picture_drops_the_stride_padding_and_the_padded_rows() {
    let s = surface();
    // 4 × 2 of a 6 × 4 surface: luma rows 0-1, chroma row 0.
    assert_eq!(
        visible_nv12(&s, 6, 4, 4, 2),
        Some(vec![10, 11, 12, 13, 16, 17, 18, 19, 100, 101, 102, 103])
    );
    // The whole surface.
    let whole = visible_nv12(&s, 6, 4, 6, 4).unwrap();
    assert_eq!(whole, s);
}

#[test]
fn sizes_that_do_not_fit_the_surface_are_refused() {
    let s = surface();
    assert_eq!(visible_nv12(&s, 6, 4, 0, 2), None);
    assert_eq!(visible_nv12(&s, 6, 4, 4, 0), None);
    assert_eq!(visible_nv12(&s, 6, 4, 3, 2), None);
    assert_eq!(visible_nv12(&s, 6, 4, 5, 2), None);
    assert_eq!(visible_nv12(&s, 6, 4, 4, 3), None);
    assert_eq!(visible_nv12(&s, 6, 4, 8, 2), None);
    assert_eq!(visible_nv12(&s, 6, 4, 4, 6), None);
    assert_eq!(visible_nv12(&s[..35], 6, 4, 4, 2), None);
    assert!(visible_nv12(&s[..36], 6, 4, 4, 2).is_some());
}

fn blob(ox: i32, oy: i32, cx: i32, cy: i32) -> Vec<u8> {
    [ox, oy, cx, cy]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

#[test]
fn the_aperture_is_read_from_its_blob() {
    assert_eq!(aperture_size(&blob(0, 0, 1920, 1080)), Some((1920, 1080)));
    assert_eq!(aperture_size(&blob(0, 0, 1920, 1080)[..15]), None);
    assert_eq!(aperture_size(&blob(1, 0, 1920, 1080)), None);
    assert_eq!(aperture_size(&blob(0, 1, 1920, 1080)), None);
    assert_eq!(aperture_size(&blob(0, 0, 0, 1080)), None);
    assert_eq!(aperture_size(&blob(0, 0, 1920, -2)), None);
    assert_eq!(aperture_size(&blob(0, 0, 1, 1)), Some((1, 1)));
}

#[cfg(not(windows))]
#[test]
fn no_decoder_is_offered_off_windows() {
    assert!(super::open_h264_decoder().is_err());
}
