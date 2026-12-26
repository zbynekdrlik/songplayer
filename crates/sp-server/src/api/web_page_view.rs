//! #415: `GET /api/v1/presentations/{id}/items/{item}/web-page/view.ws`: a
//! page in the operator's hand. It loads the page if it is not loaded, never
//! changes the program, and stays one of the loaded pages while it is open.
//! `?click=true`: a person's click opened it, so it takes the hand from another
//! page; without it (it follows the program, or joins again) it waits until the
//! hand is free.
//!
//! - Server → browser: a text `{"type":"page","width","height","state",
//!   "reason"}` (the states of `GET /api/v1/web-pages`; `width`×`height` is
//!   the space of the points) at the start, on a change and every 2 s; a
//!   binary message is the newest picture, a JPEG; `{"type":"waiting",
//!   "reason"}` (Slovak, every 2 s) while another page is in the hand;
//!   `{"type":"closed",
//!   "reason"}` (Slovak) before the server closes: another page was opened, or
//!   there is no room for this one. `{"type":"marked","text","cut"}`: the text
//!   marked in the page, empty = none, `cut` = only its start.
//!   `{"type":"ask","ask","server","kind",…}` (`sp_web::ask::Question`): the page
//!   asks and waits, in place of an older question; `{"type":"ask_over"}`:
//!   nothing is asked any more.
//! - Browser → server: `{"type":"shown"}` after each picture (the next one is
//!   sent only then, so a slow line gets fewer pictures, never old ones: all
//!   views of a page share the packed ones),
//!   `{"type":"here"}` after each text,
//!   `{"type":"answer","ask":<number>,"answer":"cancel" | {"ok":<text or
//!   null>} | {"files":[<numbers of `web_page_files`>]}}` (one to an older question does nothing), and the inputs of
//!   `…/web-page/input`. An input that does not fit is dropped.
//! - A browser that says nothing for [`IDLE`] is gone. A page of another host
//!   is refused (`403`), like the screen share's.

use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State as Extract};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sp_core::screen_share::origin_allowed;
use sp_core::web_page::WebPage;
use sp_web::ask::{Answer, Question};
use sp_web::protocol::Input;
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};
use tracing::{info, warn};

use super::screen_share::share_path;
use super::web_pages::found;
use crate::AppState;
use crate::screen_share::audio_stage::SharePath;
use crate::web_host::available;
use crate::web_host::client::InHand;
use crate::web_host::pages::{NoHand, Refused};
use crate::web_host::picture::ReadPage;
use crate::web_host::view::{LAN, Quality, TUNNEL, Which, newest};

pub const IDLE: Duration = Duration::from_secs(15);
const TELL_EVERY: Duration = Duration::from_secs(2);
/// Below the time a hand needs from marking a text to Ctrl+C.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// A send to a half-open socket is given up after this.
const SEND_WAIT: Duration = Duration::from_secs(5);
/// The longest message is an answer of `protocol::MAX_TEXT` characters.
const MAX_MESSAGE: usize = 32 * 1024;
/// A hand that is just being given back is waited for without a word: the
/// same dashboard closes one view and opens the next.
const QUIET_WAIT: Duration = Duration::from_millis(1_500);
/// The question told last, when the view may have hidden its box: no question
/// has the number 0, so the next look tells what is open, or that nothing is.
const TELL_AGAIN: Option<u64> = Some(0);
const CLOSED: &str = "Stránka bola zatvorená.";

/// How the view came to be open.
#[derive(Debug, Default, Deserialize)]
pub struct Opened {
    #[serde(default)]
    click: bool,
}

/// What the browser says.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(untagged)]
enum Said {
    Mark(Mark),
    Input(Input),
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Mark {
    Shown,
    Here,
    Answer { ask: u64, answer: Given },
}

/// The person's answer to a page's question.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Given {
    Cancel,
    Ok(Option<String>),
    /// The numbers `…/web-page/files` gave them.
    Files(Vec<u32>),
}

impl Given {
    fn to(self, hand: &InHand, ask: u64) -> bool {
        match self {
            Self::Cancel => hand.answer(ask, Answer::Cancel),
            Self::Ok(text) => hand.answer(ask, Answer::Ok { text }),
            Self::Files(files) => hand.answer_files(ask, &files),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Told {
    Page {
        width: u32,
        height: u32,
        state: &'static str,
        reason: Option<String>,
    },
    Marked {
        text: String,
        cut: bool,
    },
    Ask {
        ask: u64,
        server: String,
        #[serde(flatten)]
        question: Question,
    },
    AskOver,
    Waiting {
        reason: String,
    },
    Closed {
        reason: String,
    },
}

/// Why a view is over.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// The browser closed it.
    Left,
    /// The browser is gone without a word; it may join again.
    Broken,
    /// The server closes it, for this reason.
    Closed(&'static str),
}

#[cfg(windows)]
#[cfg_attr(test, mutants::skip)] // a graphics device
fn reader() -> Box<dyn ReadPage> {
    Box::new(crate::web_host::picture::Reader::default())
}

/// Off Windows no page gives a picture.
#[cfg(not(windows))]
fn reader() -> Box<dyn ReadPage> {
    struct Blind;
    impl ReadPage for Blind {
        fn read(
            &mut self,
            _: &crate::web_host::feed::Shown,
            _: &mut crate::web_host::picture::Nv12,
        ) -> bool {
            false
        }
    }
    Box::new(Blind)
}

pub async fn view(
    Extract(state): Extract<AppState>,
    Path(at): Path<(i64, i64)>,
    Query(opened): Query<Opened>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    upgrade(state, at, &opened, &headers, ws, reader).await
}

/// Only the dashboard's own pages may: what they ask for works on a page that
/// can be logged in somewhere.
pub(super) fn own_page(headers: &HeaderMap) -> Result<(), Box<Response>> {
    let text = |name| headers.get(name).map(|v| v.to_str().unwrap_or(""));
    if origin_allowed(text(header::ORIGIN), text(header::HOST)) {
        return Ok(());
    }
    warn!("web page: a request was refused - a page of another host");
    let why = (StatusCode::FORBIDDEN, "a page of another host");
    Err(Box::new(why.into_response()))
}

async fn upgrade(
    state: AppState,
    at: (i64, i64),
    opened: &Opened,
    headers: &HeaderMap,
    ws: WebSocketUpgrade,
    reader: fn() -> Box<dyn ReadPage>,
) -> Response {
    if let Err(r) = own_page(headers) {
        return *r;
    }
    let page = match found(&state, at, available()).await {
        Ok(page) => page,
        Err(r) => return *r,
    };
    let quality = match share_path(headers) {
        SharePath::Lan => LAN,
        SharePath::Tunnel => TUNNEL,
    };
    let click = opened.click;
    ws.max_message_size(MAX_MESSAGE)
        .on_upgrade(move |socket| async move {
            info!(
                id = at.0,
                item = at.1,
                page = page.0,
                click,
                "web page: opened"
            );
            let mut line = Line(socket);
            let end = match taken(&mut line, &state, at, page, click).await {
                Ok(mut hand) => {
                    let end = serve(&mut line, &state, &mut hand, quality, reader).await;
                    if end != End::Broken {
                        hand.given_back();
                    }
                    end
                }
                Err(end) => end,
            };
            info!(
                id = at.0,
                item = at.1,
                ?end,
                "web page: the view was closed"
            );
            if let End::Closed(reason) = end {
                let reason = reason.to_string();
                line.tell(&Told::Closed { reason }).await;
            }
        })
}

struct Line(WebSocket);

impl Line {
    /// `false`: the browser is gone.
    async fn send(&mut self, message: Message) -> bool {
        matches!(timeout(SEND_WAIT, self.0.send(message)).await, Ok(Ok(())))
    }

    async fn tell(&mut self, told: &Told) -> bool {
        let text = serde_json::to_string(told).unwrap_or_default();
        self.send(Message::Text(text.into())).await
    }
}

/// Whether the browser is gone, which said nothing for `silent`.
fn gone(silent: Duration) -> bool {
    silent > IDLE
}

/// Whether the page's state is told now; `told`: the last one and its age.
fn is_news(now: &Told, told: Option<(&Told, Duration)>) -> bool {
    told.is_none_or(|(was, age)| was != now || age >= TELL_EVERY)
}

/// What a message of the browser's end of the line means; `Ok`: it goes on.
fn heard(message: Option<Result<Message, axum::Error>>) -> Result<Message, End> {
    match message {
        None | Some(Err(_)) => Err(End::Broken),
        Some(Ok(Message::Close(_))) => Err(End::Left),
        Some(Ok(message)) => Ok(message),
    }
}

/// Take the hand for the page of item `at`, or wait for it.
async fn taken(
    line: &mut Line,
    state: &AppState,
    at: (i64, i64),
    (mut id, page): (i64, WebPage),
    click: bool,
) -> Result<InHand, End> {
    let host = &state.web_host;
    let full = End::Closed(NoHand::Full.text());
    match host.take(id, &page, click) {
        Ok(hand) => return Ok(hand),
        Err(NoHand::Full) => return Err(full),
        Err(NoHand::Taken) => {}
    }
    let mut last = Instant::now();
    let mut tell_at = last + QUIET_WAIT;
    let mut look = interval(LOOK_EVERY);
    loop {
        tokio::select! {
            message = line.0.recv() => {
                heard(message)?;
                last = Instant::now();
            }
            _ = look.tick() => {
                if gone(last.elapsed()) {
                    return Err(End::Broken);
                }
                if host.may_take(id) {
                    // It can have been changed or removed meanwhile.
                    let page = match found(state, at, true).await {
                        Ok(page) => page,
                        Err(_) => return Err(End::Closed(CLOSED)),
                    };
                    id = page.0;
                    match host.take(id, &page.1, false) {
                        Ok(hand) => return Ok(hand),
                        Err(NoHand::Full) => return Err(full),
                        Err(NoHand::Taken) => {}
                    }
                }
                if Instant::now() >= tell_at {
                    let reason = NoHand::Taken.text().to_string();
                    if !line.tell(&Told::Waiting { reason }).await {
                        return Err(End::Broken);
                    }
                    tell_at = Instant::now() + TELL_EVERY;
                }
            }
        }
    }
}

/// The page is in the hand: until the browser goes or the page is no more in
/// this hand.
async fn serve(
    line: &mut Line,
    state: &AppState,
    hand: &mut InHand,
    quality: Quality,
    reader: fn() -> Box<dyn ReadPage>,
) -> End {
    let (host, id) = (&state.web_host, hand.page);
    let eyes = host.eyes(reader);
    let mut last_word = Instant::now();
    let mut told: Option<(Told, Instant)> = None;
    let mut marked = 0;
    let mut asked = None;
    let mut look = interval(LOOK_EVERY);
    let mut frame = interval(Duration::from_secs(1) / quality.per_second);
    frame.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // The browser still draws the last one.
    let mut drawing = false;
    let mut last: Option<Which> = None;
    loop {
        tokio::select! {
            message = line.0.recv() => {
                let text = match heard(message) {
                    Err(end) => return end,
                    Ok(Message::Text(text)) => text,
                    Ok(_) => continue,
                };
                last_word = Instant::now();
                match serde_json::from_str(text.as_str()) {
                    Ok(Said::Mark(Mark::Shown)) => drawing = false,
                    Ok(Said::Mark(Mark::Here)) => {}
                    Ok(Said::Mark(Mark::Answer { ask, answer })) => {
                        if !answer.to(hand, ask) {
                            info!(page = id, "web page: an answer to no open question");
                            asked = asked.and(TELL_AGAIN); // the view hid its box
                        }
                    }
                    Ok(Said::Input(input)) => match hand.input(input) {
                        Err(Refused::NotOpen) => return End::Closed(NoHand::Taken.text()),
                        Err(Refused::NotLoaded) => return End::Closed(CLOSED),
                        // It says itself that it is not ready.
                        Ok(()) | Err(Refused::NotReady | Refused::Input(_)) => {}
                    },
                    // Never the text: it can be a password.
                    Err(_) => {
                        warn!(page = id, "web page: an unknown message was dropped");
                        asked = asked.and(TELL_AGAIN); // it can have been an answer
                    }
                }
            }
            _ = look.tick() => {
                if gone(last_word.elapsed()) {
                    return End::Broken;
                }
                let pages = host.status().pages;
                let Some(page) = pages.iter().find(|p| p.id == id) else {
                    return End::Closed(CLOSED);
                };
                if !host.still_open(id) {
                    return End::Closed(NoHand::Taken.text());
                }
                let now = Told::Page {
                    width: page.size.0,
                    height: page.size.1,
                    state: page.state.name(),
                    reason: page.reason.clone(),
                };
                let last = told.as_ref().map(|(was, at)| (was, at.elapsed()));
                if is_news(&now, last) {
                    if !line.tell(&now).await {
                        return End::Broken;
                    }
                    told = Some((now, Instant::now()));
                }
                let question = hand.question();
                let number = question.as_ref().map(|q| q.number);
                if number != asked {
                    asked = number;
                    let now = question.map_or(Told::AskOver, |q| Told::Ask {
                        ask: q.number,
                        server: q.server.clone(),
                        question: q.question.clone(),
                    });
                    if !line.tell(&now).await {
                        return End::Broken;
                    }
                }
                if let Some(new) = hand.mark_since(marked) {
                    marked = new.number;
                    let (text, cut) = (new.text.to_string(), new.cut);
                    if !line.tell(&Told::Marked { text, cut }).await {
                        return End::Broken;
                    }
                }
            }
            _ = frame.tick(), if !drawing => {
                let Some(feed) = host.feed(id) else { continue };
                let new = newest(&feed).filter(|(which, _)| last != Some(*which));
                let Some((which, shown)) = new else {
                    continue;
                };
                // A few milliseconds: what comes meanwhile waits that long.
                let packed = eyes.look(which, shown, quality).await;
                // Packed for another view, it can be the one sent before.
                let Some(packed) = packed.filter(|p| last != Some(p.which)) else {
                    continue;
                };
                if !line.send(Message::Binary(packed.jpeg)).await {
                    return End::Broken;
                }
                (last, drawing) = (Some(packed.which), true);
            }
        }
    }
}

#[cfg(test)]
#[path = "web_page_view_tests.rs"]
mod tests;
