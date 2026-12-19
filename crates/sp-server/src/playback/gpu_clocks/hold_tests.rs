//! #317: when the clocks are held, freed, tried again and set again.

use std::time::{Duration, Instant};

use super::{Hold, Retry, Verdict, Want, Watch, same_clock};

fn s(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

#[test]
fn the_clocks_are_held_while_anything_plays_and_freed_ten_minutes_after() {
    let t0 = Instant::now();
    let mut hold = Hold::default();
    assert_eq!(hold.want(t0, true, true), Want::Hold, "the first play");
    assert_eq!(hold.want(t0 + s(3600), true, true), Want::Hold);
    let stopped = t0 + s(3600);
    assert_eq!(hold.want(stopped + s(1), true, false), Want::Keep);
    assert_eq!(hold.want(stopped + s(599), true, false), Want::Keep);
    assert_eq!(hold.want(stopped + s(600), true, false), Want::Free);
    assert_eq!(hold.want(stopped + s(7200), true, false), Want::Free);
    assert_eq!(hold.want(stopped + s(7201), true, true), Want::Hold);
}

/// A pause shorter than ten minutes starts the ten minutes over.
#[test]
fn a_play_in_between_starts_the_ten_minutes_over() {
    let t0 = Instant::now();
    let mut hold = Hold::default();
    hold.want(t0, true, true);
    assert_eq!(hold.want(t0 + s(500), true, false), Want::Keep);
    assert_eq!(hold.want(t0 + s(550), true, true), Want::Hold);
    assert_eq!(hold.want(t0 + s(1149), true, false), Want::Keep);
    assert_eq!(hold.want(t0 + s(1150), true, false), Want::Free);
}

/// With nothing playing yet the ten minutes run from when the switch came
/// on: a lock an earlier run left is freed then, not in the middle of a
/// restart.
#[test]
fn nothing_played_yet_counts_from_the_switch() {
    let t0 = Instant::now();
    let mut hold = Hold::default();
    assert_eq!(hold.want(t0, true, false), Want::Keep);
    assert_eq!(hold.want(t0 + s(599), true, false), Want::Keep);
    assert_eq!(hold.want(t0 + s(600), true, false), Want::Free);
}

#[test]
fn the_switch_off_frees_at_once_and_forgets_what_played() {
    let t0 = Instant::now();
    let mut hold = Hold::default();
    hold.want(t0, true, true);
    assert_eq!(hold.want(t0 + s(1), false, true), Want::Off);
    // Back on 11 min later: the ten minutes run from here.
    assert_eq!(hold.want(t0 + s(660), true, false), Want::Keep);
    assert_eq!(hold.want(t0 + s(1259), true, false), Want::Keep);
    assert_eq!(hold.want(t0 + s(1260), true, false), Want::Free);
}

#[test]
fn a_refused_card_is_asked_again_after_a_minute_doubling_to_an_hour() {
    let mut now = Instant::now();
    let mut retry = Retry::default();
    assert!(retry.due(now), "the first try waits for nothing");
    for minutes in [1, 2, 4, 8, 16, 32, 60, 60] {
        retry.refused(now);
        let wait = s(minutes * 60);
        assert!(!retry.due(now + wait - s(1)), "{minutes} min: too early");
        assert!(retry.due(now + wait), "{minutes} min");
        now += wait;
    }
    retry.reset();
    assert!(retry.due(now));
    retry.refused(now);
    assert!(!retry.due(now + s(59)), "a try that took starts it anew");
    assert!(retry.due(now + s(60)));
}

#[test]
fn held_clocks_are_read_every_ten_seconds() {
    let t0 = Instant::now();
    let mut watch = Watch::new(t0);
    assert!(!watch.due(t0 + s(9)));
    assert!(watch.due(t0 + s(10)));
    assert_eq!(watch.read(t0 + s(10), true), Verdict::Leave);
    assert!(!watch.due(t0 + s(19)));
    assert!(watch.due(t0 + s(20)));
}

/// Clocks another program freed: set again after three reads in a row off
/// them, told once, and at most once a minute.
#[test]
fn freed_clocks_are_set_again_after_three_reads_and_told_once() {
    let t0 = Instant::now();
    let mut watch = Watch::new(t0);
    let at = |secs: u64| t0 + s(1000 + secs);
    assert_eq!(watch.read(at(0), false), Verdict::Leave);
    assert_eq!(watch.read(at(10), false), Verdict::Leave);
    assert_eq!(watch.read(at(20), false), Verdict::SetAgain { tell: true });
    watch.set_again(at(20));
    assert!(!watch.due(at(29)), "a set is as good as a read");
    // Still off: three reads by 50 s, but the minute ends at 80 s.
    for secs in [30, 40, 50, 60, 70] {
        assert_eq!(watch.read(at(secs), false), Verdict::Leave, "{secs} s");
    }
    assert_eq!(
        watch.read(at(80), false),
        Verdict::SetAgain { tell: false },
        "the same move is told once"
    );
    watch.set_again(at(80));
    // As set again, then freed once more: a new move.
    assert_eq!(watch.read(at(90), true), Verdict::Leave);
    for secs in [120, 130] {
        assert_eq!(watch.read(at(secs), false), Verdict::Leave);
    }
    assert_eq!(watch.read(at(140), false), Verdict::SetAgain { tell: true });
}

/// One read as set between two that are not starts the count over.
#[test]
fn a_read_as_set_starts_the_count_over() {
    let t0 = Instant::now();
    let mut watch = Watch::new(t0);
    let at = |secs: u64| t0 + s(1000 + secs);
    watch.read(at(0), false);
    watch.read(at(10), false);
    watch.read(at(20), true);
    assert_eq!(watch.read(at(30), false), Verdict::Leave);
    assert_eq!(watch.read(at(40), false), Verdict::Leave);
    assert_eq!(watch.read(at(50), false), Verdict::SetAgain { tell: true });
}

#[test]
fn a_clock_within_three_steps_is_the_set_one() {
    assert!(same_clock(1785, 1785));
    assert!(same_clock(1785, 1830));
    assert!(same_clock(1785, 1740));
    assert!(!same_clock(1785, 1831));
    assert!(!same_clock(1785, 1739));
    assert!(!same_clock(1785, 210), "a free card at rest");
}
