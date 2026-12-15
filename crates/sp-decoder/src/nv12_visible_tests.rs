use super::{VisibleCopy, visible_copy};
use crate::hw_decode::VideoArea;

fn area(x: i16, y: i16, width: i32, height: i32) -> Option<VideoArea> {
    Some(VideoArea {
        x,
        y,
        width,
        height,
    })
}

/// The import's 810×1080 photo, decoded 816×1088 at stride 816: the
/// visible 810×1080, its 1080 luma rows first, its 540 chroma rows from
/// after ALL 1088 decoded luma rows.
#[test]
fn a_padded_photo_is_cut_to_its_aperture() {
    let len = 816 * 1088 * 3 / 2;
    let want = VisibleCopy {
        width: 810,
        height: 1080,
        luma: 816 * 1080,
        chroma_at: 816 * 1088,
        chroma_len: 816 * 540,
    };
    let copy = visible_copy((816, 1088), area(0, 0, 810, 1080), None, 816, len);
    assert_eq!(copy, Some(want));
    assert_eq!(want.len(), 816 * 1620);
    assert!(!want.is_empty());
    // With no aperture, the native size says the same.
    let native = visible_copy((816, 1088), None, Some((810, 1080)), 816, len);
    assert_eq!(native, Some(want));
    // The aperture wins over the native size.
    let both = visible_copy(
        (816, 1088),
        area(0, 0, 810, 1080),
        Some((800, 1000)),
        816,
        len,
    );
    assert_eq!(both, Some(want));
}

/// An odd visible height takes its last chroma row too (⌈h/2⌉ rows).
#[test]
fn an_odd_height_takes_its_last_chroma_row() {
    let copy = visible_copy((208, 128), None, Some((202, 121)), 208, 208 * 192);
    assert_eq!(
        copy,
        Some(VisibleCopy {
            width: 202,
            height: 121,
            luma: 208 * 121,
            chroma_at: 208 * 128,
            chroma_len: 208 * 61,
        })
    );
}

/// Only the width padded: the rows are all the picture's, the chroma
/// right after them.
#[test]
fn a_padded_width_alone_keeps_every_row() {
    let copy = visible_copy((816, 1080), area(0, 0, 810, 1080), None, 816, 816 * 1620);
    assert_eq!(
        copy,
        Some(VisibleCopy {
            width: 810,
            height: 1080,
            luma: 816 * 1080,
            chroma_at: 816 * 1080,
            chroma_len: 816 * 540,
        })
    );
}

/// Nothing to cut, or nothing trustworthy to cut by: `None`, the buffer
/// is handed over as it is.
#[test]
fn an_unpadded_picture_or_an_unusable_aperture_is_left_as_it_is() {
    let len = 816 * 1088 * 3 / 2;
    assert_eq!(
        visible_copy((1920, 1080), None, Some((1920, 1080)), 1920, 1920 * 1620),
        None
    );
    assert_eq!(
        visible_copy((816, 1088), None, None, 816, len),
        None,
        "nothing known"
    );
    // An aperture off the origin, or larger than the decoded picture, is not used.
    assert_eq!(
        visible_copy((816, 1088), area(2, 0, 810, 1080), None, 816, len),
        None
    );
    assert_eq!(
        visible_copy((816, 1088), area(0, 4, 810, 1080), None, 816, len),
        None
    );
    assert_eq!(
        visible_copy((816, 1088), area(0, 0, 820, 1080), None, 816, len),
        None
    );
    assert_eq!(
        visible_copy((816, 1088), area(0, 0, -1, 1080), None, 816, len),
        None
    );
    // A reference larger than the decoded picture is not used either.
    assert_eq!(
        visible_copy((816, 1088), None, Some((832, 1080)), 816, len),
        None
    );
}

/// A buffer shorter than the decoded layout's chroma rows is handed over
/// as it is; one exactly long enough is cut.
#[test]
fn a_short_buffer_is_left_as_it_is() {
    let exact = 816 * 1088 + 816 * 540;
    assert!(visible_copy((816, 1088), area(0, 0, 810, 1080), None, 816, exact).is_some());
    assert_eq!(
        visible_copy((816, 1088), area(0, 0, 810, 1080), None, 816, exact - 1),
        None
    );
}
