//! #380: the scrubbing rules.

use super::*;

fn at(strip: usize, picture: usize) -> Place {
    Place { strip, picture }
}

#[test]
fn a_position_is_in_its_hundredth_and_the_end_in_the_last_one() {
    assert_eq!(place(0, 200_000), Some(at(0, 0)));
    assert_eq!(place(1_999, 200_000), Some(at(0, 0)));
    assert_eq!(place(2_000, 200_000), Some(at(0, 1)));
    assert_eq!(place(20_000, 200_000), Some(at(1, 0)));
    assert_eq!(place(139_000, 200_000), Some(at(6, 9)));
    assert_eq!(place(200_000, 200_000), Some(at(9, 9)));
    assert_eq!(place(u64::MAX, 200_000), Some(at(9, 9)), "past the end");
    assert_eq!(place(5, 0), None, "no length yet");
}

#[test]
fn a_picture_shows_the_middle_of_its_part() {
    assert_eq!(picture_ms(at(0, 0), 200_000), 1_000);
    assert_eq!(picture_ms(at(6, 9), 200_000), 139_000);
    assert_eq!(picture_ms(at(9, 9), 7_200_000), 7_164_000);
    for strip in 0..STRIPS {
        for picture in 0..PICTURES {
            let p = at(strip, picture);
            assert_eq!(place(picture_ms(p, 213_000), 213_000), Some(p));
        }
    }
}

#[test]
fn the_strip_under_the_finger_comes_first_then_its_neighbours() {
    let mut ready = [false; STRIPS];
    let mut asked = Vec::new();
    // Bounded: a `next_strip` that never says None (a mutant) must fail
    // this test, never loop and fill the memory (it took CI runners down).
    for _ in 0..=STRIPS {
        let Some(s) = next_strip(7, &ready) else {
            break;
        };
        ready[s] = true;
        asked.push(s);
    }
    assert_eq!(asked, [7, 8, 6, 9, 5, 4, 3, 2, 1, 0]);
}

#[test]
fn the_pointer_reads_whole_seconds_between_the_knob_s_ends() {
    let ms = |x| pointer_ms(x, 420.0, 200_000);
    assert_eq!(ms(10.0), 0);
    assert_eq!(ms(210.0), 100_000);
    assert_eq!(ms(410.0), 200_000);
    assert_eq!(ms(111.0), 51_000, "50.5 s rounds");
    assert_eq!((ms(-50.0), ms(900.0)), (0, 200_000), "beside the bar");
    assert_eq!(pointer_ms(410.0, 420.0, 65_600), 65_000, "never past it");
    assert_eq!(pointer_ms(15.0, 20.0, 200_000), 0, "no room to run");
    assert_eq!(pointer_ms(5.0, 10.0, 200_000), 0);
}

#[test]
fn a_press_on_the_knob_holds_it_where_it_was_taken() {
    // The knob's centre is at 10 + 0.5 * 400 = 210.
    let hold = |x, finger| knob_hold(x, 420.0, 100_000, 200_000, finger);
    assert_eq!(hold(210.0, false), Some(0.0));
    assert_eq!(hold(204.0, false), Some(-6.0));
    assert_eq!(hold(220.0, false), Some(10.0));
    assert_eq!(hold(220.5, false), None, "a mouse beside it jumps");
    assert_eq!(hold(232.0, true), Some(22.0));
    assert_eq!(hold(187.5, true), None);
    assert_eq!(knob_hold(10.0, 420.0, 0, 0, false), Some(0.0), "no length");
}

#[test]
fn along_the_bar_is_a_share_of_the_length() {
    assert_eq!(along(50_000, 200_000), 0.25);
    assert_eq!(along(300_000, 200_000), 1.0);
    assert_eq!(along(5, 0), 0.0);
}

#[test]
fn the_keys() {
    let act = |key| key_act(key, false, false);
    assert_eq!(act("ArrowLeft"), Some(KeyAct::Nudge(-5_000)));
    assert_eq!(act("ArrowRight"), Some(KeyAct::Nudge(5_000)));
    assert_eq!(act("Home"), Some(KeyAct::ToStart));
    assert_eq!(act(" "), Some(KeyAct::PlayPause));
    assert_eq!((act("Enter"), act("End"), act("a")), (None, None, None));
}

#[test]
fn a_held_arrow_goes_on_a_held_space_or_home_acts_once() {
    let held = |key| key_act(key, true, false);
    assert_eq!(held("ArrowRight"), Some(KeyAct::Nudge(5_000)));
    assert_eq!(held(" "), Some(KeyAct::Held));
    assert_eq!(held("Home"), Some(KeyAct::Held));
    assert_eq!(held("a"), None);
}

#[test]
fn a_key_that_belongs_elsewhere_is_left_alone() {
    for key in ["ArrowLeft", "ArrowRight", "Home", " "] {
        assert_eq!(key_act(key, false, true), None);
        assert_eq!(key_act(key, true, true), None);
    }
}
