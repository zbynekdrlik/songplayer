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
fn one_odd_window_moves_nothing() {
    let mut p = Phone::new();
    p.cast(6_000, true, |_| 0);
    p.cast(4_000, false, |ms| if ms < 2_100 { 900 } else { 0 });
    p.cast(6_000, true, |_| 0);
    assert!(p.moved.is_empty(), "{:?}", p.moved);
}

/// Under a still screen a long delay looks like lost sound; once it is over
/// the move is taken back, and no more than that.
#[test]
fn a_move_for_a_delay_is_taken_back() {
    let mut p = Phone::new();
    p.cast(6_000, true, |_| 0);
    p.cast(9_000, false, |_| 400);
    assert_eq!(p.moved, [400 * MS]);
    p.cast(9_000, true, |_| 0);
    assert_eq!((p.moved, p.lost), (vec![400 * MS, -400 * MS], 0));
}

/// A slide changes on a still screen and its one picture comes late: the
/// sound is as it was.
#[test]
fn a_late_picture_on_a_still_screen_moves_no_sound() {
    for late in [150, 300, 3_000] {
        let mut p = Phone::new();
        p.cast(6_000, true, |_| 0);
        p.cast(6_000, false, |_| 0);
        p.l.video(-(30 + late) * MS);
        p.cast(12_000, false, |_| 0);
        p.cast(12_000, true, |_| 0);
        assert!(p.moved.is_empty(), "{late}: {:?}", p.moved);
    }
}

/// The cast's first picture is late, and nothing moves before the screen
/// does: neither then nor under a later delay of both streams.
#[test]
fn a_late_first_picture_is_no_measure() {
    let mut p = Phone::new();
    p.l.video(-330 * MS);
    p.cast(9_000, false, |_| 0);
    p.cast(9_000, true, |_| 0);
    p.cast(9_000, true, |_| 250);
    p.cast(9_000, true, |_| 0);
    assert!(p.moved.is_empty(), "{:?}", p.moved);
    p.lost = 500 * MS;
    p.cast(9_000, true, |_| 0);
    assert_eq!((p.moved, p.lost), (vec![500 * MS], 0));
}

/// The cast begins in a queue, both streams late alike.
#[test]
fn a_cast_begun_late_is_not_moved_when_it_catches_up() {
    let mut p = Phone::new();
    p.cast(6_000, true, |_| 600);
    p.cast(9_000, true, |_| 0);
    assert!(p.moved.is_empty(), "{:?}", p.moved);
}

/// The phone's clock runs fast against ours, for hours, after a real move:
/// both streams' stamps come ever earlier, and that is nothing to take back.
#[test]
fn a_fast_clock_takes_no_move_back() {
    // the stamps ahead of the arrivals, and behind them all the time
    for start in [0, 900] {
        let mut p = Phone::new();
        p.cast(6_000, true, |_| start);
        p.lost = 700 * MS;
        p.cast(9_000, true, |_| start);
        p.cast(600_000, true, |ms| start - ms / 1_000);
        assert_eq!((p.moved, p.lost), (vec![700 * MS], 0), "{start}");
    }
}

/// Sound is lost while the last picture was a late one: what is sure is
/// added at once, the rest with the next picture.
#[test]
fn lost_sound_beside_a_late_picture_is_added_in_two_steps() {
    let mut p = Phone::new();
    p.cast(6_000, true, |_| 0);
    p.cast(3_000, false, |_| 0);
    p.l.video(-330 * MS);
    p.cast(3_000, false, |_| 0);
    p.lost = 1_500 * MS;
    p.cast(9_000, false, |_| 0);
    assert_eq!(p.moved, [1_200 * MS]);
    p.cast(9_000, true, |_| 0);
    assert_eq!((p.moved, p.lost), (vec![1_200 * MS, 300 * MS], 0));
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
