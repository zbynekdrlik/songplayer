use super::*;

const SLOT: i64 = 333_333;
/// 5 ms of transport.
const LATE: i64 = 50_000;

fn run(slots: impl IntoIterator<Item = i64>, late: i64) -> Vec<Arrived> {
    slots
        .into_iter()
        .map(|slot| Arrived {
            slot,
            late_100ns: late,
        })
        .collect()
}

/// `0..=9`, then from slot `to` on, every later frame's lateness less by
/// `step`.
fn stepped(to: i64, step: i64) -> Vec<Arrived> {
    [run(0..10, LATE), run(to..to + 10, LATE - step)].concat()
}

#[test]
fn a_forward_step_is_found_with_its_size() {
    // +260.3 ms: 7 slots of relabel, the next boundary 26.97 ms early.
    let side = stepped(17, 2_603_000);
    assert_eq!(
        steps(&side, &side),
        [Found {
            picture_at: 10,
            sound_at: 10,
            slots: 7,
            after: 9,
            ms: 260.3
        }]
    );
}

#[test]
fn a_backward_step_is_found() {
    // -19.8 ms: the same stamp twice; -51.039 ms: one slot back.
    let same = stepped(9, -198_000);
    let found = steps(&same, &same);
    assert_eq!((found[0].slots, found[0].ms), (-1, -19.8));
    let back = stepped(8, -510_390);
    let found = steps(&back, &back);
    assert_eq!((found[0].slots, found[0].ms), (-2, -51.0));
}

#[test]
fn boundaries_that_were_never_sent_are_no_clock_step() {
    // The same hole in both sides, and what follows is as late as before.
    let hole = stepped(12, 0);
    assert_eq!(steps(&hole, &hole), []);
    // The same stamp sent twice, and nothing moved.
    let twice = stepped(9, 0);
    assert_eq!(steps(&twice, &twice), []);
}

#[test]
fn a_sender_that_fell_behind_and_skipped_is_no_clock_step() {
    // On time, then 4 slots late, then it skips 4 and is on time again.
    let side = [
        run(0..5, LATE),
        run(5..10, LATE + 4 * SLOT),
        run(14..20, LATE),
    ]
    .concat();
    assert_eq!(steps(&side, &side), []);
    // Twice: the late run between the two holes proves nothing either.
    let twice = [
        run(0..5, LATE),
        run(6..10, LATE + 4 * SLOT),
        run(14..20, LATE),
    ]
    .concat();
    assert_eq!(steps(&twice, &twice), []);
}

#[test]
fn a_jump_of_one_side_or_by_other_slots_is_no_clock_step() {
    let side = stepped(17, 2_603_000);
    let whole = run(0..20, LATE);
    assert_eq!(steps(&side, &whole), []);
    assert_eq!(steps(&whole, &side), []);
    assert_eq!(steps(&side, &stepped(18, 2_603_000)), []);
    // Both jumped, only one moved against its arrivals.
    assert_eq!(steps(&side, &stepped(17, 0)), []);
    assert_eq!(steps(&stepped(17, 0), &side), []);
}

#[test]
fn the_size_must_fit_the_jump() {
    // The next stamp 3 slots newer: a step of 2 to 3 slots, a quarter spare.
    for (moved, is) in [
        (1.74, false),
        (1.75, true),
        (3.25, true),
        (3.26, false),
        (-2.5, false),
    ] {
        assert_eq!(is_step(3, moved), is, "{moved}");
    }
    // The same stamp again: less than a slot back, and more than jitter.
    for (moved, is) in [(-0.24, false), (-0.25, true), (-1.25, true), (0.2, false)] {
        assert_eq!(is_step(0, moved), is, "{moved}");
    }
}

#[test]
fn two_steps_are_both_found_each_against_the_run_before_it() {
    let side = [
        run(0..10, LATE),
        run(12..20, LATE - 2 * SLOT - 100_000),
        run(23..30, LATE - 6 * SLOT),
    ]
    .concat();
    let found = steps(&side, &side);
    assert_eq!(
        found.iter().map(|f| (f.after, f.slots)).collect::<Vec<_>>(),
        [(9, 2), (19, 3)]
    );
    assert_eq!((found[0].ms, found[1].ms), (76.7, 123.3));
}

#[test]
fn the_sides_may_have_other_breaks_between() {
    // The sound lost a block before the step.
    let picture = stepped(17, 2_603_000);
    let mut sound = picture.clone();
    sound.remove(4);
    let found = steps(&picture, &sound);
    assert_eq!((found[0].picture_at, found[0].sound_at), (10, 9));
}

#[test]
fn a_step_stands_on_the_axis_where_it_came() {
    let found = Found {
        picture_at: 0,
        sound_at: 0,
        slots: 7,
        after: 44,
        ms: 260.3,
    };
    let step = found.on_axis(30);
    assert_eq!((step.t_s, step.ms), (0.5, 260.3));
}
