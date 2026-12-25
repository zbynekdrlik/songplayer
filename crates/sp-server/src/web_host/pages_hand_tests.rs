//! Tests of the mouse button held on a page (#415).

use super::super::tests::{came, page, ready, run_of, started, work};
use super::super::{CLICKED_MS, Why};
use super::*;
use crate::web_host::pages::Refused;

const PRESS: Input = Input::Press {
    x: 5,
    y: 6,
    count: 1,
};

/// Page 1 in the hand of a view that holds the button; what comes next is
/// new.
fn held() -> Pages {
    let mut p = started();
    p.take(1, &page(1), true, 0).unwrap();
    work(&mut p, 0);
    let at = run_of(&p, 1);
    came(&mut p, at, 200, 0);
    p.input(1, PRESS, 1).unwrap();
    p.input(1, Input::Move { x: 40, y: 50 }, 2).unwrap();
    assert_eq!(work(&mut p, 2).len(), 2);
    p
}

fn sent(p: &Pages, input: Input) -> Command {
    Command::Input {
        page: run_of(p, 1),
        input,
    }
}

const UP: Input = Input::Release { x: 40, y: 50 };

#[test]
fn a_held_button_goes_up_once() {
    let mut p = held();
    p.input(1, Input::Release { x: 7, y: 8 }, 3).unwrap();
    assert_eq!(work(&mut p, 3), [sent(&p, Input::Release { x: 7, y: 8 })]);
    // Neither of these has a button to let go.
    p.input(1, Input::Release { x: 7, y: 8 }, 4).unwrap();
    p.input(1, Input::Move { x: 1, y: 1 }, 4).unwrap();
    p.let_go(1);
    p.let_go(77);
    let moved = sent(&p, Input::Move { x: 1, y: 1 });
    assert_eq!(work(&mut p, 4), [moved]);
}

#[test]
fn a_button_whose_view_is_gone_goes_up_where_the_mouse_was() {
    let mut p = held();
    p.let_go(1);
    assert_eq!(work(&mut p, 3), [sent(&p, UP)]);
    p.let_go(1);
    assert_eq!(work(&mut p, 3), []);
}

#[test]
fn a_button_held_on_a_page_in_nobodys_hand_goes_up() {
    let mut p = held();
    p.tick(3);
    assert_eq!(work(&mut p, 3), [], "its view is open");
    // Another page is opened: the first one is out of the hand.
    ready(&mut p, 2, Why::Clicked, 4);
    p.tick(5);
    assert_eq!(work(&mut p, 5), [sent(&p, UP)]);
    // Pressed over the API, with no view: as long as the hand holds.
    p.view_closed(1, false, 5);
    p.load(1, &page(1), Why::Clicked, 10).unwrap();
    p.input(1, PRESS, 10).unwrap();
    work(&mut p, 10);
    p.tick(9 + CLICKED_MS);
    assert_eq!(work(&mut p, 10), []);
    p.tick(10 + CLICKED_MS);
    let up = sent(&p, Input::Release { x: 5, y: 6 });
    assert_eq!(work(&mut p, 10), [up]);
}

#[test]
fn a_button_goes_up_on_a_page_that_failed_but_not_in_another_host() {
    let mut p = held();
    let at = run_of(&p, 1);
    p.crashed(at, false, 3);
    assert_eq!(p.input(1, PRESS, 3), Err(Refused::NotReady));
    assert_eq!(p.input(1, UP, 3), Ok(()));
    assert_eq!(work(&mut p, 3), [sent(&p, UP)]);
    let mut p = held();
    p.host_ended(None, 3);
    p.let_go(1);
    assert_eq!(work(&mut p, 3), []);
    let mut p = held();
    p.host_started(3);
    work(&mut p, 3);
    p.let_go(1);
    assert_eq!(work(&mut p, 3), [], "the new page was never pressed");
}

#[test]
fn a_marked_text_is_told_once_and_goes_with_its_document() {
    let mut p = held();
    let at = run_of(&p, 1);
    assert!(p.mark_since(1, 0).is_none(), "nothing was marked");
    p.marked(at, "Amen", true);
    let mark = p.mark_since(1, 0).unwrap();
    assert_eq!((mark.number, &*mark.text, mark.cut), (1, "Amen", true));
    assert!(p.mark_since(1, 1).is_none());
    p.marked(at, "Amen", true);
    assert!(p.mark_since(1, 1).is_none(), "the same one");
    p.marked(at, "Amen", false);
    assert!(p.mark_since(1, 1).is_some_and(|m| !m.cut));
    let old = Page { run: 0, ..at };
    p.marked(old, "of another opening", false);
    assert!(p.mark_since(1, 2).is_none());
    assert!(p.mark_since(77, 0).is_none());
    p.committed(at, 9);
    assert!(p.mark_since(1, 2).is_some_and(|m| m.text.is_empty()));
    p.marked(at, "Amen", false);
    p.host_started(10);
    assert!(p.mark_since(1, 4).is_some_and(|m| m.text.is_empty()));
}
