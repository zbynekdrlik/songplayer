//! #317: when the clocks are held, freed, tried again and set again.

use std::time::{Duration, Instant};

use super::{Hold, Reading, Retry, Stall, StallWatch, Verdict, Want, Watch, judge, same_clock};
use crate::playback::gpu_clocks::card::Clocks;
use crate::playback::gpu_clocks::nvml::{
    HW_POWER_BRAKE, HW_SLOWDOWN, HW_THERMAL_SLOWDOWN, SW_POWER_CAP, SW_THERMAL_SLOWDOWN,
};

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
    assert_eq!(watch.read(t0 + s(10), Reading::On), Verdict::Leave);
    assert!(!watch.due(t0 + s(19)));
    assert!(watch.due(t0 + s(20)));
}

/// Clocks another program freed: set again after three reads in a row off
/// them, 1 min after they were set, then each time twice as long after,
/// and told once.
#[test]
fn freed_clocks_are_set_again_with_a_growing_wait_and_told_once() {
    let t0 = Instant::now();
    let mut watch = Watch::new(t0);
    let at = |secs: u64| t0 + s(1000 + secs);
    assert_eq!(watch.read(at(0), Reading::Off), Verdict::Leave);
    assert_eq!(watch.read(at(10), Reading::Off), Verdict::Leave);
    let first = watch.read(at(20), Reading::Off);
    assert_eq!(first, Verdict::SetAgain { tell: true });
    watch.set_again(at(20));
    assert!(!watch.due(at(29)), "a set is as good as a read");
    // Still off: the next set waits 2 min, the one after 4.
    for secs in (30..=130).step_by(10) {
        let verdict = watch.read(at(secs), Reading::Off);
        assert_eq!(verdict, Verdict::Leave, "{secs} s");
    }
    let second = watch.read(at(140), Reading::Off);
    assert_eq!(second, Verdict::SetAgain { tell: false }, "told once");
    watch.set_again(at(140));
    assert_eq!(watch.read(at(370), Reading::Off), Verdict::Leave);
    let third = watch.read(at(380), Reading::Off);
    assert_eq!(third, Verdict::SetAgain { tell: false });
}

/// The instants (s after the first set) a card that keeps reading off,
/// read every 10 s, is set again over `until` s.
fn reapplies(until: u64) -> Vec<u64> {
    let t0 = Instant::now();
    let mut watch = Watch::new(t0);
    let mut sets = Vec::new();
    for secs in (10..=until).step_by(10) {
        let now = t0 + s(secs);
        if let Verdict::SetAgain { .. } = watch.read(now, Reading::Off) {
            watch.set_again(now);
            sets.push(secs);
        }
    }
    sets
}

/// Four hours off the set clocks: 8 re-applies, the wait at most an hour
/// (never one a minute: 240).
#[test]
fn the_wait_doubles_up_to_an_hour() {
    assert_eq!(
        reapplies(14_400),
        [60, 180, 420, 900, 1_860, 3_780, 7_380, 10_980]
    );
}

/// A move is news again, and the wait starts over, only after 10 min on
/// the set clocks without a break.
#[test]
fn ten_minutes_on_the_set_clocks_make_a_move_news_again() {
    let t0 = Instant::now();
    let mut watch = Watch::new(t0);
    let at = |secs: u64| t0 + s(secs);
    let read = |watch: &mut Watch, from: u64, to: u64, reading| {
        let verdicts: Vec<(u64, Verdict)> = (from..=to)
            .step_by(10)
            .map(|secs| (secs, watch.read(at(secs), reading)))
            .filter(|(_, v)| *v != Verdict::Leave)
            .collect();
        verdicts
    };
    let told = Verdict::SetAgain { tell: true };
    assert_eq!(read(&mut watch, 10, 60, Reading::Off), [(60, told)]);
    watch.set_again(at(60));
    // 9 min 50 s on the set clocks: not settled.
    assert_eq!(read(&mut watch, 70, 660, Reading::On), []);
    let quiet = Verdict::SetAgain { tell: false };
    assert_eq!(read(&mut watch, 670, 690, Reading::Off), [(690, quiet)]);
    watch.set_again(at(690));
    // 10 min on them: the next move is told, after a minute's wait again.
    assert_eq!(read(&mut watch, 700, 1_300, Reading::On), []);
    assert_eq!(
        read(&mut watch, 1_310, 1_330, Reading::Off),
        [(1_330, told)]
    );
    watch.set_again(at(1_330));
    assert_eq!(
        read(&mut watch, 1_340, 1_450, Reading::Off),
        [(1_450, quiet)]
    );
}

/// A card that throttles is never set again: said once when it has read off
/// the set clocks three times in a row, and again only after 10 min on them.
#[test]
fn a_throttling_card_is_told_once_and_left_alone() {
    let t0 = Instant::now();
    let mut watch = Watch::new(t0);
    let at = |secs: u64| t0 + s(secs);
    assert_eq!(watch.read(at(10), Reading::Throttled), Verdict::Leave);
    assert_eq!(watch.read(at(20), Reading::Throttled), Verdict::Leave);
    assert_eq!(watch.shown(), None, "two reads show nothing yet");
    assert_eq!(watch.read(at(30), Reading::Throttled), Verdict::Throttling);
    assert_eq!(watch.shown(), Some(Reading::Throttled));
    for secs in (40..=3_600).step_by(10) {
        let verdict = watch.read(at(secs), Reading::Throttled);
        assert_eq!(verdict, Verdict::Leave, "{secs} s");
    }
    // Back on the set clocks for a while, then throttling again: not news.
    assert_eq!(watch.read(at(3_610), Reading::On), Verdict::Leave);
    assert_eq!(watch.shown(), None);
    for secs in [3_620, 3_630] {
        watch.read(at(secs), Reading::Throttled);
    }
    let again = watch.read(at(3_640), Reading::Throttled);
    assert_eq!(again, Verdict::Leave, "not news");
    assert_eq!(watch.shown(), Some(Reading::Throttled));
    for secs in (3_650..=4_250).step_by(10) {
        watch.read(at(secs), Reading::On);
    }
    for secs in [4_260, 4_270] {
        watch.read(at(secs), Reading::Throttled);
    }
    let settled = watch.read(at(4_280), Reading::Throttled);
    assert_eq!(settled, Verdict::Throttling);
}

/// Throttled reads count with freed ones: three in a row show the last; a
/// freed read after a throttle can be set again at once (its wait over).
#[test]
fn a_throttle_and_a_move_are_one_run_off_the_set_clocks() {
    let t0 = Instant::now();
    let mut watch = Watch::new(t0);
    let at = |secs: u64| t0 + s(secs);
    watch.read(at(60), Reading::Throttled);
    watch.read(at(70), Reading::Off);
    assert_eq!(watch.shown(), None);
    let third = watch.read(at(80), Reading::Throttled);
    assert_eq!(third, Verdict::Throttling);
    let fourth = watch.read(at(90), Reading::Off);
    assert_eq!(fourth, Verdict::SetAgain { tell: true });
    assert_eq!(watch.shown(), Some(Reading::Off));
}

/// What the reads show: the last reading once three in a row said it.
#[test]
fn the_reads_show_a_move_only_after_three_in_a_row() {
    let t0 = Instant::now();
    let mut watch = Watch::new(t0);
    assert_eq!(watch.shown(), None, "just set");
    watch.read(t0 + s(10), Reading::Off);
    watch.read(t0 + s(20), Reading::Off);
    assert_eq!(watch.shown(), None);
    watch.read(t0 + s(30), Reading::Off);
    assert_eq!(watch.shown(), Some(Reading::Off));
    watch.read(t0 + s(40), Reading::Throttled);
    assert_eq!(
        watch.shown(),
        Some(Reading::Throttled),
        "still off the set clocks"
    );
    watch.read(t0 + s(50), Reading::On);
    assert_eq!(watch.shown(), None);
}

/// A read the card could not answer counts as a read for the cadence.
#[test]
fn a_read_given_up_waits_ten_seconds_too() {
    let t0 = Instant::now();
    let mut watch = Watch::new(t0);
    watch.skip(t0 + s(10));
    assert!(!watch.due(t0 + s(19)));
    assert!(watch.due(t0 + s(20)));
}

/// The clocks a card reads at, and what it says limits them.
fn at(graphics_mhz: u32, memory_mhz: u32, reasons: Option<u64>) -> Clocks {
    Clocks {
        graphics_mhz,
        memory_mhz,
        reasons,
    }
}

#[test]
fn a_read_within_three_steps_of_the_set_clocks_is_on() {
    let set = (Some(1785), Some(9501));
    assert_eq!(judge(set.0, set.1, &at(1785, 9501, None)), Reading::On);
    assert_eq!(judge(set.0, set.1, &at(1830, 9456, None)), Reading::On);
    let capped = at(1740, 9546, Some(SW_POWER_CAP));
    assert_eq!(judge(set.0, set.1, &capped), Reading::On);
}

/// Under the graphics clock with a reason that holds it there = throttled;
/// with none, or one that is no throttle, = freed.
#[test]
fn a_graphics_clock_under_the_set_one_is_throttled_only_with_a_reason() {
    for reason in [
        SW_POWER_CAP,
        HW_SLOWDOWN,
        SW_THERMAL_SLOWDOWN,
        HW_THERMAL_SLOWDOWN,
        HW_POWER_BRAKE,
    ] {
        let read = at(1500, 9501, Some(reason | 0x1));
        assert_eq!(judge(Some(1785), Some(9501), &read), Reading::Throttled);
    }
    let unnamed = at(1500, 9501, None);
    assert_eq!(judge(Some(1785), Some(9501), &unnamed), Reading::Off);
    let idle = at(1500, 9501, Some(0x1));
    assert_eq!(judge(Some(1785), Some(9501), &idle), Reading::Off);
}

/// Above the set clock, or the memory off it, is no throttle whatever the
/// card says.
#[test]
fn a_clock_above_or_a_low_memory_clock_is_freed() {
    let above = at(1950, 9501, Some(SW_POWER_CAP));
    assert_eq!(judge(Some(1785), Some(9501), &above), Reading::Off);
    let memory = at(1500, 9251, Some(SW_POWER_CAP));
    assert_eq!(judge(Some(1785), Some(9501), &memory), Reading::Off);
    let memory_only = at(1785, 9251, Some(SW_POWER_CAP));
    assert_eq!(judge(Some(1785), Some(9501), &memory_only), Reading::Off);
}

/// A clock that is not set is not judged.
#[test]
fn a_clock_not_set_is_not_judged() {
    assert_eq!(judge(Some(1785), None, &at(1785, 405, None)), Reading::On);
    assert_eq!(judge(None, Some(9501), &at(210, 9501, None)), Reading::On);
    assert_eq!(judge(None, Some(9501), &at(210, 405, None)), Reading::Off);
}

/// A step older than the bound is a hung call: told when it starts, its
/// end once.
#[test]
fn a_step_older_than_the_bound_is_a_hung_call() {
    let mut stall = StallWatch::default();
    let bound = s(10);
    assert_eq!(stall.check(s(1), bound), Stall::Fine);
    assert_eq!(stall.check(s(10), bound), Stall::Fine, "the bound itself");
    assert_eq!(stall.check(s(11), bound), Stall::Hung { tell: true });
    assert_eq!(stall.check(s(16), bound), Stall::Hung { tell: false });
    assert_eq!(stall.check(s(0), bound), Stall::Back);
    assert_eq!(stall.check(s(1), bound), Stall::Fine);
    assert_eq!(stall.check(s(30), bound), Stall::Hung { tell: true });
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
