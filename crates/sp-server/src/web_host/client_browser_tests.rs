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
    let second = rig.web.take(*id, settings, true).unwrap();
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
