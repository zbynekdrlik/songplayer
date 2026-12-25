//! Tests of the client for what a whole browser does (#415 phase 3), against
//! the host of `client_tests.rs`.

use super::tests::{Host, READY, Rig, rig};
use super::*;

/// A page that is there, in the hand of a view.
async fn in_hand() -> (Rig, Host, Page, InHand) {
    let mut rig = rig(&["https://a.sk/"], &[]).await;
    let (id, page) = rig.pages[0].clone();
    let hand = rig.web.take(id, &page, true).unwrap();
    let mut host = rig.host().await;
    host.hello().await;
    let (page, ..) = host.opened().await;
    assert_eq!(host.next().await, Command::Watch { page, on: true });
    host.say(Event::Committed { page }).await;
    host.say(Event::Loaded { page, status: 200 }).await;
    rig.until(0, READY).await;
    (rig, host, page, hand)
}

#[tokio::test]
async fn a_view_that_ends_lets_the_button_it_holds_go() {
    let (rig, mut host, page, mut hand) = in_hand().await;
    let (x, y) = (3, 4);
    let input = |input| Command::Input { page, input };
    let press = Input::Press { x, y, count: 1 };
    // A second view of the page that holds nothing lets nothing go.
    let (id, settings) = &rig.pages[0];
    let mut second = rig.web.take(*id, settings, true).unwrap();
    let over = Input::Move { x: 1, y: 1 };
    second.input(over.clone()).unwrap();
    assert_eq!(host.next().await, input(over));
    hand.input(press.clone()).unwrap();
    assert_eq!(host.next().await, input(press.clone()));
    drop(second);
    hand.input(Input::Release { x: 9, y: 9 }).unwrap();
    let up = Input::Release { x: 9, y: 9 };
    assert_eq!(host.next().await, input(up));
    hand.input(press.clone()).unwrap();
    assert_eq!(host.next().await, input(press));
    // Not let go by what is refused.
    let off = Input::Release { x: -1, y: 0 };
    assert!(hand.input(off).is_err());
    hand.given_back();
    assert_eq!(host.next().await, input(Input::Release { x, y }));
}

#[tokio::test]
async fn the_marked_text_reaches_the_view_of_its_page() {
    let (rig, mut host, page, hand) = in_hand().await;
    host.say(Event::marked(page, "Amen")).await;
    rig.until_that("a marked text", || hand.mark_since(0).is_some())
        .await;
    assert_eq!(&*hand.mark_since(0).unwrap().text, "Amen");
}

#[tokio::test]
async fn a_view_answers_the_question_of_its_page() {
    let (rig, mut host, page, hand) = in_hand().await;
    let ask = 4;
    let asked = |question| Event::Asked {
        page,
        ask,
        server: "a.sk".into(),
        question,
    };
    host.say(asked(Question::prompt("Meno?", "Ján"))).await;
    rig.until_that("a question", || hand.question().is_some())
        .await;
    let question = hand.question().unwrap();
    assert_eq!(question.question, Question::prompt("Meno?", "Ján"));
    let text = Some("Eva".to_string());
    let answer = Answer::Ok { text };
    assert!(!hand.answer(question.number + 1, answer.clone()));
    assert!(hand.answer(question.number, answer.clone()));
    assert_eq!(host.next().await, Command::Answer { page, ask, answer });
    host.say(asked(Question::alert("a"))).await;
    rig.until_that("a question", || hand.question().is_some())
        .await;
    host.say(Event::AskOver { page, ask }).await;
    rig.until_that("no question", || hand.question().is_none())
        .await;
    drop(hand);
    assert_eq!(host.next().await, Command::Watch { page, on: false });
}
