//! Tests of a page's questions (#415).

use super::super::Why;
use super::super::tests::{came, page, run_of, started, work};
use super::*;
use sp_web::protocol::Input;

const NOW: i64 = 5;

fn ok(text: Option<&str>) -> Answer {
    let text = text.map(str::to_string);
    Answer::Ok { text }
}

fn sent(page: Page, ask: u64, answer: Answer) -> Command {
    Command::Answer { page, ask, answer }
}

fn asks(p: &mut Pages, at: Page, theirs: u64) -> bool {
    p.asked(at, theirs, "a.sk".into(), Question::confirm("?"))
}

/// Page `id` in the hand of one view, with its document there.
fn open(p: &mut Pages, id: i64) -> Page {
    p.take(id, &page(id), true, 0).unwrap();
    work(p, 0);
    let at = run_of(p, id);
    came(p, at, 200, 0);
    at
}

fn number(p: &Pages, id: i64) -> Option<u64> {
    p.question(id).map(|q| q.number)
}

#[test]
fn an_answer_goes_to_its_question_only() {
    let mut p = started();
    let at = open(&mut p, 1);
    assert!(asks(&mut p, at, 1));
    assert!(asks(&mut p, at, 2));
    let question = p.question(1).unwrap();
    assert_eq!((question.number, &*question.server), (1, "a.sk"));
    assert_eq!(question.question, Question::confirm("?"));
    assert!(!p.answer(1, 1, ok(Some("no text was asked for"))));
    assert!(!p.answer(1, 9, ok(None)));
    assert!(!p.answer(77, 1, ok(None)));
    assert_eq!(work(&mut p, NOW), []);
    assert!(p.answer(1, 1, ok(None)));
    assert!(!p.answer(1, 1, Answer::Cancel), "it is over");
    assert_eq!(work(&mut p, NOW), [sent(at, 1, ok(None))]);
    assert_eq!(number(&p, 1), Some(2));
    assert!(p.answer(1, 2, Answer::Cancel));
    assert_eq!(work(&mut p, NOW), [sent(at, 2, Answer::Cancel)]);
    assert_eq!(number(&p, 1), None);
}

#[test]
fn numbers_go_on_over_pages_and_hosts() {
    let mut p = started();
    let first = open(&mut p, 1);
    assert!(asks(&mut p, first, 1));
    p.host_started(NOW);
    assert_eq!(number(&p, 1), None, "it went with its host");
    work(&mut p, NOW);
    assert!(!asks(&mut p, first, 2), "of the last host");
    let again = run_of(&p, 1);
    assert!(asks(&mut p, again, 1));
    assert_eq!(number(&p, 1), Some(2));
    let other = open(&mut p, 2);
    assert!(asks(&mut p, other, 1));
    assert_eq!(number(&p, 2), Some(3));
    p.ask_over(first, 1);
    assert_eq!(number(&p, 1), Some(2));
    p.ask_over(again, 1);
    assert_eq!(number(&p, 1), None);
    assert_eq!(work(&mut p, NOW), []);
}

#[test]
fn a_page_may_ask_while_a_view_of_it_is_open() {
    let mut p = started();
    p.load(1, &page(1), Why::Live(9), 0).unwrap();
    let opened = work(&mut p, 0);
    assert!(matches!(opened[..], [Command::Open { .. }]), "{opened:?}");
    let at = run_of(&p, 1);
    let watch = |on| Command::Watch { page: at, on };
    p.committed(at, 0);
    assert!(!asks(&mut p, at, 1), "nobody looks");
    assert_eq!(work(&mut p, NOW), [sent(at, 1, Answer::Cancel)]);
    p.take(1, &page(1), true, NOW).unwrap();
    assert_eq!(work(&mut p, NOW), [watch(true)]);
    p.take(1, &page(1), true, NOW).unwrap();
    assert!(asks(&mut p, at, 2));
    p.view_closed(1, false, NOW);
    assert_eq!(number(&p, 1), Some(1), "the second view is open");
    assert_eq!(work(&mut p, NOW), []);
    p.view_closed(1, true, NOW);
    assert_eq!(number(&p, 1), None);
    // The host cancels what is open by that.
    assert_eq!(work(&mut p, NOW), [watch(false)]);
}

#[test]
fn a_page_opened_for_a_view_may_ask_from_its_start() {
    let mut p = Pages::default();
    p.take(1, &page(1), true, 0).unwrap();
    assert_eq!(work(&mut p, 0), []);
    for _ in 0..2 {
        p.host_started(NOW);
        let sent = work(&mut p, NOW);
        let page = run_of(&p, 1);
        assert!(matches!(sent[0], Command::Open { .. }));
        assert_eq!(sent[1..], [Command::Watch { page, on: true }]);
    }
}

#[test]
fn what_takes_the_page_away_cancels_its_question() {
    type Away = fn(&mut Pages, Page);
    let told: [Away; 4] = [
        |p, _| p.input(1, Input::Back, NOW).unwrap(),
        |p, _| p.input(1, Input::Reload, NOW).unwrap(),
        |p, at| p.committed(at, NOW),
        |p, _| p.edit(1, &page(2), NOW),
    ];
    for (n, away) in told.into_iter().enumerate() {
        let mut p = started();
        let at = open(&mut p, 1);
        asks(&mut p, at, 7);
        away(&mut p, at);
        assert_eq!(number(&p, 1), None, "{n}");
        assert_eq!(work(&mut p, NOW)[0], sent(at, 7, Answer::Cancel), "{n}");
    }
    // The host has no such question any more.
    let gone: [Away; 3] = [
        |p, at| p.crashed(at, false, NOW),
        |p, _| p.host_ended(None, NOW),
        |p, _| p.host_started(NOW),
    ];
    for (n, away) in gone.into_iter().enumerate() {
        let mut p = started();
        let at = open(&mut p, 1);
        asks(&mut p, at, 7);
        away(&mut p, at);
        assert_eq!(number(&p, 1), None, "{n}");
        let sent = work(&mut p, NOW);
        assert!(
            !sent.iter().any(|c| matches!(c, Command::Answer { .. })),
            "{n}"
        );
    }
    // Typing does not.
    let mut p = started();
    let at = open(&mut p, 1);
    asks(&mut p, at, 7);
    p.input(1, Input::Move { x: 1, y: 1 }, NOW).unwrap();
    assert_eq!(number(&p, 1), Some(1));
}

#[test]
fn an_address_that_is_refused_ends_the_question_with_its_page() {
    let mut p = started();
    let at = open(&mut p, 1);
    p.edit(1, &page(2), NOW);
    asks(&mut p, at, 7);
    let url = page(2).url;
    p.checked(at, &url, Err(super::super::Failure::Unchecked), NOW);
    assert_eq!(number(&p, 1), None);
}
