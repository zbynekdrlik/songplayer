use super::*;

const MS: i64 = 1_000;

/// A phone sending 50 sound packets a second and pictures between them.
struct Phone {
    l: Lipsync,
    at: i64,
    /// What the sound's stamps lack.
    lost: i64,
    moved: Vec<i64>,
}

impl Phone {
    fn new() -> Self {
        Self {
            l: Lipsync::default(),
            at: 7_000 * MS,
            lost: 0,
            moved: Vec::new(),
        }
    }

    /// `ms` of the cast, each packet late by `late(ms)`.
    fn cast(&mut self, ms: i64, pictures: bool, late: impl Fn(i64) -> i64) {
        for i in 0..ms / 20 {
            self.at += 20 * MS;
            let late = late(i * 20) * MS;
            if pictures {
                self.l.video(-30 * MS - late);
            }
            if let Some(m) = self.l.audio(-late - self.lost, self.at) {
                self.lost -= m;
                self.moved.push(m);
            }
        }
    }
}

#[test]
fn an_even_cast_is_never_moved() {
    let mut p = Phone::new();
    p.cast(60_000, true, |ms| ms % 80);
    assert!(p.moved.is_empty(), "{:?}", p.moved);
}

#[test]
fn lost_sound_is_added_once_and_then_all_is_even() {
    let mut p = Phone::new();
    p.cast(6_000, true, |_| 0);
    p.lost = 700 * MS;
    p.cast(9_000, true, |_| 0);
    assert_eq!((p.moved.clone(), p.lost), (vec![700 * MS], 0));
    p.lost = 300 * MS;
    p.cast(30_000, true, |_| 0);
    assert_eq!((p.moved, p.lost), (vec![700 * MS, 300 * MS], 0));
}

#[test]
fn the_tolerance_is_left_alone_and_more_is_not() {
    for (lost, moved) in [(TOLERANCE_US, 0), (TOLERANCE_US + 1, 1)] {
        let mut p = Phone::new();
        p.cast(6_000, true, |_| 0);
        p.lost = lost;
        p.cast(20_000, true, |_| 0);
        assert_eq!(p.moved.len(), moved, "{lost}");
    }
}

/// The Wi-Fi stands and then hurries: both streams late alike.
#[test]
fn a_delay_of_both_streams_moves_nothing() {
    let mut p = Phone::new();
    p.cast(6_000, true, |_| 0);
    p.cast(9_000, true, |ms| (9_000 - ms) / 4);
    p.cast(9_000, true, |_| 400);
    assert!(p.moved.is_empty(), "{:?}", p.moved);
}

/// Music under a still picture: the last pictures' own time stands.
#[test]
fn lost_sound_shows_under_a_still_screen_too() {
    let mut p = Phone::new();
    p.cast(6_000, true, |_| 0);
    p.cast(6_000, false, |_| 0);
    p.lost = 1_500 * MS;
    p.cast(9_000, false, |_| 0);
    assert_eq!((p.moved, p.lost), (vec![1_500 * MS], 0));
}

#[test]
fn one_odd_window_moves_nothing_and_a_change_undone_is_moved_back() {
    let mut p = Phone::new();
    p.cast(6_000, true, |_| 0);
    p.cast(4_000, false, |ms| if ms < 2_100 { 900 } else { 0 });
    p.cast(6_000, true, |_| 0);
    assert!(p.moved.is_empty(), "{:?}", p.moved);
    p.lost = -400 * MS;
    p.cast(9_000, true, |_| 0);
    assert_eq!((p.moved, p.lost), (vec![-400 * MS], 0));
}

#[test]
fn with_no_picture_yet_there_is_nothing_to_compare() {
    let mut p = Phone::new();
    p.cast(6_000, false, |_| 0);
    p.lost = 900 * MS;
    p.cast(9_000, false, |_| 0);
    assert!(p.moved.is_empty(), "{:?}", p.moved);
}

/// A window is over at its whole length, and the packet then opens the next.
#[test]
fn a_window_ends_at_its_length() {
    let mut l = Lipsync::default();
    l.video(0);
    let mut at = 0;
    for ahead in [0, -300 * MS] {
        assert_eq!(l.audio(ahead, at), None);
        at += WINDOW_US;
    }
    assert_eq!(l.audio(-300 * MS, at), None);
    assert_eq!(l.audio(-300 * MS, at + WINDOW_US), Some(300 * MS));
}
