//! Tests of a page in the operator's browser (#415), over a real socket. The
//! host is played by its feed.

use std::net::SocketAddr;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sp_core::web_page::WebPage;
#[cfg(not(windows))]
use sp_web::protocol::Picture;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error, Message as Msg};

use super::*;
use crate::api::routes::tests::test_state;
use crate::presentation::store;
use crate::web_host::feed::Shown;
use crate::web_host::picture::Nv12;
use crate::web_host::tests::SHOWS_PAGES;

type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Every picture is grey.
fn grey() -> Box<dyn ReadPage> {
    struct Grey;
    impl ReadPage for Grey {
        fn read(&mut self, _: &Shown, picture: &mut Nv12) -> bool {
            *picture = Nv12 {
                width: 32,
                height: 16,
                bytes: vec![128; 32 * 16 * 3 / 2],
            };
            true
        }
    }
    Box::new(Grey)
}

/// A server with a presentation of two pages.
async fn server() -> (AppState, SocketAddr, i64, Vec<i64>) {
    SHOWS_PAGES.set(true);
    let state = test_state().await;
    let id = store::create(&state.pool, "a").await.unwrap();
    let mut items = Vec::new();
    for n in 0..2 {
        let page = WebPage {
            url: format!("https://p{n}.sk/"),
            height: 700,
            ..WebPage::default()
        };
        let added = store::add_web_page(&state.pool, id, "t", &page, n).await;
        items.push(added.unwrap().0);
    }
    let route = axum::routing::get(
        |Extract(state): Extract<AppState>,
         Path(at): Path<(i64, i64)>,
         Query(opened): Query<Opened>,
         headers: HeaderMap,
         ws: WebSocketUpgrade| async move {
            upgrade(state, at, &opened, &headers, ws, grey).await
        },
    );
    let app = axum::Router::new()
        .route("/{id}/{item}", route)
        .with_state(state.clone())
        .merge(crate::api::router(state.clone(), None));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (state, at, id, items)
}

async fn next(client: &mut Client) -> Msg {
    let message = timeout(Duration::from_secs(10), client.next()).await;
    message.expect("a message").expect("open").expect("whole")
}

/// The next text that says something new.
async fn told(client: &mut Client) -> Value {
    loop {
        if let Msg::Text(text) = next(client).await {
            return serde_json::from_str(text.as_str()).unwrap();
        }
    }
}

/// The next text that is not the page's state.
async fn news(client: &mut Client) -> Value {
    loop {
        let told = told(client).await;
        if told["type"] != "page" {
            return told;
        }
    }
}

async fn say(client: &mut Client, what: Value) {
    client
        .send(Msg::Text(what.to_string().into()))
        .await
        .unwrap();
}

#[cfg(not(windows))]
fn picture(state: &AppState, slot: usize) {
    let page = &state.web_host.status().pages[0];
    page.feed.picture(Picture {
        set: 1,
        slot,
        at_100ns: 0,
    });
}

#[tokio::test]
async fn the_newest_picture_comes_when_the_last_one_is_drawn() {
    let (state, at, id, items) = server().await;
    let url = format!("ws://{at}/{id}/{}", items[0]);
    let (mut client, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let page =
        json!({"type": "page", "width": 1920, "height": 700, "state": "loading", "reason": null});
    assert_eq!(told(&mut client).await, page);
    let status = state.web_host.status();
    assert!(status.pages[0].clicked && !status.pages[0].live);
    #[cfg(not(windows))]
    {
        status.pages[0]
            .feed
            .textures(crate::web_host::feed::TextureSet {
                set: 1,
                width: 32,
                height: 16,
                pixels: sp_web::protocol::Pixels::Bgra8,
                adapter: 1,
                textures: vec![1, 2],
            });
        picture(&state, 0);
        let Msg::Binary(jpeg) = next(&mut client).await else {
            panic!("no picture");
        };
        assert_eq!(jpeg[..2], [0xFF, 0xD8]);
        // Not drawn yet: only texts come, however many pictures there are.
        picture(&state, 1);
        picture(&state, 0);
        let Msg::Text(text) = next(&mut client).await else {
            panic!("a picture before the last one was drawn");
        };
        let text: Value = serde_json::from_str(text.as_str()).unwrap();
        assert_eq!(text, page);
        say(&mut client, json!({"type": "shown"})).await;
        assert!(matches!(next(&mut client).await, Msg::Binary(_)));
        // The same picture is not sent twice.
        say(&mut client, json!({"type": "shown"})).await;
        assert!(matches!(next(&mut client).await, Msg::Text(_)));
    }
}

#[tokio::test]
async fn only_the_page_clicked_last_stays_in_the_hand() {
    let (state, at, id, items) = server().await;
    let url = |item: i64| format!("ws://{at}/{id}/{item}");
    let (mut first, _) = tokio_tungstenite::connect_async(url(items[0]))
        .await
        .unwrap();
    assert_eq!(told(&mut first).await["type"], "page");
    // Not ready, off the page, unknown: the view stays.
    say(&mut first, json!({"type": "click", "x": 1, "y": 1})).await;
    say(&mut first, json!({"type": "click", "x": 1, "y": 700})).await;
    say(&mut first, json!({"type": "sing"})).await;
    // The longest text, of the longest characters.
    let long = "\u{1F600}".repeat(1000);
    say(&mut first, json!({"type": "text", "text": long})).await;
    say(&mut first, json!({"type": "here"})).await;
    assert_eq!(told(&mut first).await["type"], "page");
    let closed = json!({"type": "closed", "reason": "Otvorená je iná stránka."});
    let waiting = json!({"type": "waiting", "reason": "Otvorená je iná stránka."});
    // One that only follows the program, or joins again, finds it taken.
    let asked = Instant::now();
    let (mut follows, _) = tokio_tungstenite::connect_async(url(items[1]))
        .await
        .unwrap();
    assert_eq!(told(&mut follows).await, waiting);
    assert!(asked.elapsed() >= QUIET_WAIT, "it is said too early");
    let status = state.web_host.status();
    assert_eq!(status.pages.len(), 1, "nothing was loaded for it");
    assert!(status.pages[0].clicked);
    let start = Instant::now();
    assert_eq!(told(&mut follows).await, waiting, "and goes on");
    assert!(start.elapsed() > Duration::from_secs(1), "not all the time");
    drop(follows);
    let click = format!("{}?click=true", url(items[1]));
    let (mut second, _) = tokio_tungstenite::connect_async(click).await.unwrap();
    assert_eq!(told(&mut second).await["type"], "page");
    let mut last = told(&mut first).await;
    if last["type"] == "page" {
        last = told(&mut first).await;
    }
    assert_eq!(last, closed);
    // An item removed from the presentation takes its view along.
    state
        .web_host
        .close_for_test(state.web_host.status().pages[1].id);
    let gone = json!({"type": "closed", "reason": "Stránka bola zatvorená."});
    let mut last = told(&mut second).await;
    if last["type"] == "page" {
        last = told(&mut second).await;
    }
    assert_eq!(last, gone);
}

/// One operator: the dashboard closes the view of one page and opens the next.
#[tokio::test]
async fn the_next_view_gets_the_hand_when_the_last_one_is_closed() {
    let (state, at, id, items) = server().await;
    let url = |item: i64| format!("ws://{at}/{id}/{item}");
    let open = async |item: i64| {
        let opened = tokio_tungstenite::connect_async(url(item)).await;
        opened.unwrap().0
    };
    let mut first = open(items[0]).await;
    assert_eq!(told(&mut first).await["type"], "page");
    let mut second = open(items[1]).await;
    first.close(None).await.unwrap();
    assert_eq!(told(&mut second).await["type"], "page", "without a word");
    // The page of the one that waits is changed meanwhile.
    let mut third = open(items[0]).await;
    assert_eq!(told(&mut third).await["type"], "waiting");
    let new = WebPage {
        url: "https://p7.sk/".into(),
        height: 900,
        ..WebPage::default()
    };
    let set = store::set_web_page(&state.pool, id, items[0], &new).await;
    assert!(set.unwrap());
    // Its line breaks: it has the time to join again, then the hand is free.
    drop(second);
    let start = Instant::now();
    let page = loop {
        let told = told(&mut third).await;
        if told["type"] == "page" {
            break told;
        }
    };
    assert_eq!(page["height"], 900);
    let waited = start.elapsed();
    assert!(waited >= Duration::from_secs(4), "{waited:?}");
}

#[tokio::test]
async fn a_page_removed_while_it_is_waited_for_is_said() {
    let (state, at, id, items) = server().await;
    let url = |item: i64| format!("ws://{at}/{id}/{item}");
    let (mut first, _) = tokio_tungstenite::connect_async(url(items[0]))
        .await
        .unwrap();
    assert_eq!(told(&mut first).await["type"], "page");
    let (mut second, _) = tokio_tungstenite::connect_async(url(items[1]))
        .await
        .unwrap();
    assert_eq!(told(&mut second).await["type"], "waiting");
    sqlx::query("DELETE FROM presentation_items WHERE id = ?")
        .bind(items[1])
        .execute(&state.pool)
        .await
        .unwrap();
    first.close(None).await.unwrap();
    let gone = json!({"type": "closed", "reason": "Stránka bola zatvorená."});
    let mut last = told(&mut second).await;
    if last["type"] == "waiting" {
        last = told(&mut second).await;
    }
    assert_eq!(last, gone);
    // Three that must stay: no room for a fourth.
    let page = WebPage {
        keep_loaded: true,
        ..WebPage::default()
    };
    for n in 101..=103 {
        state
            .web_host
            .load(n, &page, crate::web_host::pages::Why::Live(n))
            .unwrap();
    }
    let (mut third, _) = tokio_tungstenite::connect_async(url(items[0]))
        .await
        .unwrap();
    let full = json!({"type": "closed", "reason": NoHand::Full.text()});
    assert_eq!(told(&mut third).await, full);
}

#[tokio::test]
async fn a_foreign_page_an_unknown_item_and_a_server_without_a_host_are_refused() {
    let (_state, at, id, items) = server().await;
    let path = |item: i64| format!("/api/v1/presentations/{id}/items/{item}/web-page/view.ws");
    let open = async |item: i64, origin: String| {
        let mut request = format!("ws://{at}{}", path(item))
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("Origin", origin.parse().unwrap());
        match tokio_tungstenite::connect_async(request).await {
            Ok(_) => 101,
            Err(Error::Http(answer)) => answer.status().as_u16(),
            Err(e) => panic!("{e}"),
        }
    };
    let own = format!("http://{at}");
    assert_eq!(open(items[0], own.clone()).await, 101);
    assert_eq!(open(items[0], "https://evil.example".into()).await, 403);
    assert_eq!(open(-1, own.clone()).await, 404);
    SHOWS_PAGES.set(false);
    assert_eq!(open(items[0], own).await, 409);
}

#[cfg(not(windows))]
#[test]
fn off_windows_no_page_gives_a_picture() {
    let shown = Shown {
        textures: std::sync::Arc::new(crate::web_host::feed::TextureSet {
            set: 1,
            width: 32,
            height: 16,
            pixels: sp_web::protocol::Pixels::Bgra8,
            adapter: 1,
            textures: vec![1],
        }),
        slot: 0,
        at_100ns: 0,
    };
    let mut picture = Nv12::default();
    assert!(!reader().read(&shown, &mut picture));
    assert_eq!(picture, Nv12::default());
}

#[test]
fn what_the_browser_says_is_read() {
    let read = |text: &str| serde_json::from_str::<Said>(text).ok();
    assert_eq!(read(r#"{"type":"shown"}"#), Some(Said::Mark(Mark::Shown)));
    assert_eq!(read(r#"{"type":"here"}"#), Some(Said::Mark(Mark::Here)));
    let moved = Said::Input(Input::Move { x: 1, y: 2 });
    assert_eq!(read(r#"{"type":"move","x":1,"y":2}"#), Some(moved));
    assert_eq!(read(r#"{"type":"zoom"}"#), None);
}

#[test]
fn a_silent_browser_is_gone_and_a_state_is_told_when_it_is_news() {
    assert!(!gone(IDLE));
    assert!(gone(IDLE + Duration::from_millis(1)));
    let state = |state| Told::Page {
        width: 2,
        height: 2,
        state,
        reason: None,
    };
    let (ready, just) = (state("ready"), Duration::from_millis(250));
    assert!(is_news(&ready, None));
    assert!(!is_news(&ready, Some((&ready, just))));
    assert!(is_news(&ready, Some((&state("loading"), just))));
    assert!(is_news(&ready, Some((&ready, TELL_EVERY))));
}

#[tokio::test]
async fn the_marked_text_is_told_to_the_open_view_once() {
    let (state, at, id, items) = server().await;
    let url = format!("ws://{at}/{id}/{}", items[0]);
    let (mut client, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    assert_eq!(told(&mut client).await["type"], "page");
    let page = state.web_host.status().pages[0].id;
    state.web_host.mark_for_test(page, "Amen");
    let marked = |text: &str| json!({"type": "marked", "text": text, "cut": false});
    assert_eq!(news(&mut client).await, marked("Amen"));
    state.web_host.mark_for_test(page, "");
    assert_eq!(news(&mut client).await, marked(""));
}

#[tokio::test]
async fn a_question_is_told_and_answered_over_the_view() {
    let (state, at, id, items) = server().await;
    let url = format!("ws://{at}/{id}/{}", items[0]);
    let (mut client, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    assert_eq!(told(&mut client).await["type"], "page");
    let web = &state.web_host;
    let page = web.status().pages[0].id;
    web.ask_for_test(page, 1, Question::confirm("Naozaj?"));
    web.ask_for_test(page, 2, Question::prompt("Meno?", "Eva"));
    let confirm =
        json!({"type": "ask", "ask": 1, "server": "a.sk", "kind": "confirm", "text": "Naozaj?"});
    assert_eq!(news(&mut client).await, confirm);
    let answer = |ask: u64, answer: Value| json!({"type": "answer", "ask": ask, "answer": answer});
    // None of these answers it.
    // The view hid its box, so the question is told again.
    for no in [
        answer(9, json!("cancel")),
        answer(1, json!({"ok": "text"})),
        json!({"type": "answer"}),
    ] {
        say(&mut client, no).await;
        assert_eq!(news(&mut client).await, confirm);
    }
    say(&mut client, answer(1, json!({"ok": null}))).await;
    let prompt = json!({"type": "ask", "ask": 2, "server": "a.sk", "kind": "prompt", "text": "Meno?", "default": "Eva"});
    assert_eq!(news(&mut client).await, prompt);
    say(&mut client, answer(1, json!({"ok": null}))).await;
    assert_eq!(news(&mut client).await, prompt);
    // The longest one passes.
    let most = "😀".repeat(sp_web::protocol::MAX_TEXT);
    say(&mut client, answer(2, json!({"ok": most}))).await;
    // Refused before the view was told that it is over: it still is told.
    say(&mut client, answer(2, json!("cancel"))).await;
    assert_eq!(news(&mut client).await, json!({"type": "ask_over"}));
    web.ask_for_test(page, 3, Question::alert("a"));
    assert_eq!(news(&mut client).await["ask"], 3);
    drop(client);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while web.question_for_test(page).is_some() {
        assert!(tokio::time::Instant::now() < deadline, "still asked");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn files_are_given_by_their_numbers() {
    let (state, at, id, items) = server().await;
    let dir = tempfile::tempdir().unwrap();
    let web = &state.web_host;
    web.files_in(dir.path().join("f"));
    let url = format!("ws://{at}/{id}/{}", items[0]);
    let (mut client, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    assert_eq!(told(&mut client).await["type"], "page");
    let page = web.status().pages[0].id;
    web.ask_for_test(page, 1, Question::file(true, [".png"]));
    let asked = json!({"type": "ask", "ask": 1, "server": "a.sk", "kind": "file", "many": true, "accept": ".png"});
    assert_eq!(news(&mut client).await, asked);
    let slot = web.file_slot(page, 1, "a.png").unwrap();
    assert!(web.file_came(page, 1, &slot));
    say(
        &mut client,
        json!({"type": "answer", "ask": 1, "answer": {"files": [1]}}),
    )
    .await;
    assert_eq!(news(&mut client).await, json!({"type": "ask_over"}));
}
