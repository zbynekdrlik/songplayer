//! The converter on pictures worked out by hand.

use super::*;

#[test]
fn uyvy_to_nv12_is_exact_on_a_known_4x2_picture() {
    // Row 0: U0 Y0 V0 Y1 | U1 Y2 V1 Y3; row 1 the same layout.
    let src = [
        10, 1, 20, 2, 30, 3, 40, 4, //
        13, 5, 23, 6, 33, 7, 44, 8,
    ];
    let mut out = vec![99u8; 3];
    assert!(uyvy_to_nv12(&src, 4, 2, 8, &mut out));
    assert_eq!(
        out,
        vec![
            1, 2, 3, 4, 5, 6, 7, 8, // luma
            12, 22, 32, 42, // (U, V) = rounded row-pair means
        ]
    );
}

#[test]
fn uyvy_to_nv12_skips_row_padding_and_handles_two_row_pairs() {
    // 2×4, stride 6 (2 padding bytes per row, 0xEE).
    let src = [
        100, 1, 200, 2, 0xEE, 0xEE, //
        101, 3, 202, 4, 0xEE, 0xEE, //
        50, 5, 60, 6, 0xEE, 0xEE, //
        52, 7, 61, 8, 0xEE, 0xEE,
    ];
    let mut out = Vec::new();
    assert!(uyvy_to_nv12(&src, 2, 4, 6, &mut out));
    assert_eq!(out, vec![1, 2, 3, 4, 5, 6, 7, 8, 101, 201, 51, 61]);
}

#[test]
fn uyvy_to_nv12_rejects_what_it_cannot_convert() {
    let src = [0u8; 64];
    let cases: [(usize, usize, usize, usize); 8] = [
        (0, 2, 8, 16),  // zero width
        (4, 0, 8, 16),  // zero height
        (3, 2, 8, 16),  // odd width
        (4, 3, 8, 24),  // odd height
        (4, 2, 7, 16),  // stride under 2 × width
        (4, 2, 8, 15),  // src one byte short
        (4, 4, 8, 31),  // a taller one, one byte short
        (4, 2, 16, 23), // the last row of a padded picture is short
    ];
    for (w, h, stride, len) in cases {
        let mut out = vec![1u8; 4];
        assert!(
            !uyvy_to_nv12(&src[..len], w, h, stride, &mut out),
            "{w}x{h} stride {stride} len {len}"
        );
        assert!(out.is_empty(), "the output is cleared");
    }
    // The exact minimum is accepted.
    let mut out = Vec::new();
    assert!(uyvy_to_nv12(&src[..16], 4, 2, 8, &mut out));
    assert_eq!(out.len(), 12);
    // A part cut out of a picture ends with its own last row.
    assert!(uyvy_to_nv12(&src[..24], 4, 2, 16, &mut out));
}
