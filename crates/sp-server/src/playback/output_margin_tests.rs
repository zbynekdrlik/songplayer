//! #289 step 3: the margins' figures, the thin and the late blocks.

use super::*;

#[test]
fn the_figures_are_the_middle_the_lowest_hundredth_and_the_least() {
    assert_eq!(figures([]), None);
    assert_eq!(
        figures([7]),
        Some(MarginStatus {
            p50: 7,
            p99: 7,
            min: 7
        })
    );
    // 1..=200 in reverse: two of them are the lowest hundredth.
    assert_eq!(
        figures((1..=200).rev()),
        Some(MarginStatus {
            p50: 101,
            p99: 3,
            min: 1
        })
    );
}

#[test]
fn a_margin_under_5_ms_is_thin_and_a_negative_one_is_not() {
    let mut h = HandOffs::default();
    for m in [-1, 50_000, 900_000] {
        h.came(m);
        assert_eq!(h.thin(), 0, "{m}");
    }
    h.came(0);
    h.came(49_999);
    assert_eq!((h.thin(), h.late()), (2, 0));
    assert_eq!((h.note_late(), h.late()), (1, 1));
}

/// The first block shows at once, then the figures move once a second; only
/// the last minute counts.
#[test]
fn the_figures_refresh_once_a_second_over_the_last_minute() {
    let min = |h: &HandOffs| h.margin_us().unwrap().min;
    let mut h = HandOffs::default();
    assert_eq!(h.margin_us(), None);
    h.came(1_000);
    assert_eq!(min(&h), 100);
    for _ in 0..29 {
        h.came(500);
    }
    assert_eq!(min(&h), 100, "a second is not over");
    h.came(500);
    assert_eq!(min(&h), 50);
    // 1 799 more: the 50 µs ones are still in the window's last places.
    for _ in 0..1_800 {
        h.came(2_000);
    }
    assert_eq!(h.margins.len(), 1_800);
    for _ in 0..30 {
        h.came(2_000);
    }
    assert_eq!(min(&h), 200, "over a minute old: gone");
}
