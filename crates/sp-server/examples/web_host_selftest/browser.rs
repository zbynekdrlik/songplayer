//! What a whole browser does beyond clicking and typing (#415 phase 3), with
//! `browser.html`.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use sp_core::web_page::WebPage;
use sp_server::presentation::store;
use sp_server::web_host::client::InHand;
use sp_server::web_host::pages::{PageStatus, State, Why};
use sp_server::web_host::stored;
use sp_web::ask::{Answer, Question};
use sp_web::protocol::{Input, Key};
use tokio::time::sleep;

use super::{BESIDE, Test};

/// On the page's slider: its left end and its middle.
const SLIDER_AT: (i32, i32) = (110, 120);
const SLIDER_MIDDLE: i32 = 600;

/// Left of the page's verse, on it, and right of its end.
const VERSE_FROM: (i32, i32) = (101, 230);
const VERSE: &str = "Haleluja, ľúbezný deň";
const BEHIND_VERSE: i32 = 900;

/// The buttons that open a message box.
const ALERT_AT: (i32, i32) = (200, 330);
const CONFIRM_AT: (i32, i32) = (200, 430);
const PROMPT_AT: (i32, i32) = (200, 530);

/// The buttons of the fields for files.
const ONE_AT: (i32, i32) = (150, 620);
const MANY_AT: (i32, i32) = (150, 720);

fn press(at: (i32, i32)) -> Input {
    press_nth(at, 1)
}

fn press_nth((x, y): (i32, i32), count: u8) -> Input {
    Input::Press { x, y, count }
}

impl Test {
    async fn stored(&self, item: i64) -> Result<(i64, WebPage), String> {
        let found = stored::of_item(&self.pool, self.presentation, item).await;
        found.map_err(|e| e.to_string())?.ok_or("no page".into())
    }

    /// A view of item `item`'s page, opened by a click.
    async fn view(&self, item: i64) -> Result<InHand, String> {
        let (id, page) = self.stored(item).await?;
        let hand = self.web.take(id, &page, true);
        hand.map_err(|e| e.text().to_string())
    }

    /// Wait until the page's last word of `kind` `fits`.
    async fn said_that(&mut self, what: &str, kind: &str, fits: impl Fn(&Value) -> bool) {
        let mut seen = None;
        for _ in 0..200 {
            seen = self.server.said.all(kind).pop();
            if seen.as_ref().is_some_and(&fits) {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        let ok = seen.as_ref().is_some_and(&fits);
        self.check(what, ok, seen);
    }

    fn give(&mut self, hand: &mut InHand, input: Input) {
        if let Err(e) = hand.input(input.clone()) {
            self.check(&format!("{input:?} is taken"), false, e);
        }
    }

    pub(super) async fn whole_browser(&mut self) -> Result<(), String> {
        let (item, id, _) = self.open(&self.url("page.test", "/browser")).await?;
        // The browser drops what comes before the page's first picture.
        sleep(Duration::from_secs(2)).await;
        self.dragging(item).await?;
        self.marking(item).await?;
        self.message_boxes(item).await?;
        self.files(item, id).await?;
        self.remove(item, id).await?;
        let mut left = self.given();
        for _ in 0..200 {
            if left.is_empty() {
                break;
            }
            sleep(Duration::from_millis(100)).await;
            left = self.given();
        }
        self.check("its files are deleted", left.is_empty(), left);
        self.signing_out().await
    }

    async fn remove(&mut self, item: i64, id: i64) -> Result<(), String> {
        store::remove(&self.pool, self.presentation, item)
            .await
            .map_err(|e| e.to_string())?;
        for _ in 0..100 {
            if self.page(id).is_none() {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        let gone = self.page(id).is_none();
        self.check("a removed page is closed", gone, gone);
        Ok(())
    }

    async fn signing_out(&mut self) -> Result<(), String> {
        self.server.said.clear();
        let (item, id, _) = self.open(&self.url("page.test", "/browser")).await?;
        self.said_that("a login is there", "logins", |v| {
            *v == json!(["kept=yes", "yes"])
        })
        .await;
        // Written to the disk, which Chromium does after a while.
        sleep(Duration::from_secs(2)).await;
        let starts = self.web.status().starts;
        self.server.said.clear();
        let done = self.web.sign_out().await;
        self.check("signing out of every page", done.is_ok(), done);
        // First: a new host with a new profile can be slow on a loaded runner,
        // and one that says nothing for `SILENCE` is started again.
        let ready = |p: &PageStatus| matches!(p.state, State::Ready { .. });
        let (ok, state) = self.state(id, ready).await;
        self.check("it is there again", ok, state);
        self.said_that("the page is loaded with no login", "logins", |v| {
            *v == json!(["", null])
        })
        .await;
        let now = self.web.status().starts;
        self.check("by a new host", now > starts, (starts, now));
        self.remove(item, id).await
    }

    /// Wait until the text marked in the page is `want`.
    async fn marked(&mut self, what: &str, hand: &InHand, want: &str) {
        let mut seen = None;
        for _ in 0..200 {
            seen = hand.mark_since(0).map(|m| m.text.to_string());
            if seen.as_deref() == Some(want) {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        self.check(what, seen.as_deref() == Some(want), seen);
    }

    async fn marking(&mut self, item: i64) -> Result<(), String> {
        let mut hand = self.view(item).await?;
        self.give(&mut hand, press(VERSE_FROM));
        let y = VERSE_FROM.1;
        for x in (VERSE_FROM.0..=BEHIND_VERSE).step_by(100) {
            self.give(&mut hand, Input::Move { x, y });
        }
        let x = BEHIND_VERSE;
        self.give(&mut hand, Input::Release { x, y });
        self.marked("a text is marked by dragging", &hand, VERSE)
            .await;
        // A click beside it takes the mark away; a double one marks a word.
        let (x, y) = (BESIDE.0 as i32, BESIDE.1 as i32);
        self.give(&mut hand, Input::Click { x, y, count: 1 });
        self.marked("a click takes the mark away", &hand, "").await;
        let (x, y) = (VERSE_FROM.0 + 40, VERSE_FROM.1);
        for count in [1, 2] {
            self.give(&mut hand, press_nth((x, y), count));
            self.give(&mut hand, Input::Release { x, y });
        }
        self.marked("a double press marks a word", &hand, "Haleluja")
            .await;
        Ok(())
    }

    /// Wait until the page asks `want`; the question's number.
    async fn asks(&mut self, hand: &InHand, want: Question) -> u64 {
        let mut seen = None;
        for _ in 0..200 {
            seen = hand.question();
            if seen.is_some() {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        let ok = seen.as_ref().is_some_and(|a| a.question == want);
        let whose = seen
            .as_ref()
            .is_some_and(|a| a.server.starts_with("page.test"));
        self.check(
            &format!("the page asks {want:?}"),
            ok && whose,
            seen.is_some(),
        );
        seen.map_or(0, |a| a.number)
    }

    fn tap(&mut self, hand: &mut InHand, (x, y): (i32, i32)) {
        self.give(hand, Input::Click { x, y, count: 1 });
    }

    async fn message_boxes(&mut self, item: i64) -> Result<(), String> {
        let mut hand = self.view(item).await?;
        let ok = |text: Option<&str>| Answer::Ok {
            text: text.map(str::to_string),
        };
        let prompt = || Question::prompt("Meno?", "Ján");
        self.tap(&mut hand, ALERT_AT);
        let first = self.asks(&hand, Question::alert("Dobrý deň")).await;
        let waits = self.server.said.all("read");
        self.check("an alert waits for its reader", waits.is_empty(), waits);
        // The page stands meanwhile, and what it is given does no harm.
        self.give(&mut hand, Input::Key { key: Key::Tab });
        self.check("an alert is read", hand.answer(first, ok(None)), first);
        self.said_that("the page goes on after an alert", "read", |v| v == "read")
            .await;
        for (answer, want) in [(ok(None), true), (Answer::Cancel, false)] {
            self.tap(&mut hand, CONFIRM_AT);
            let ask = self.asks(&hand, Question::confirm("Naozaj?")).await;
            let late = hand.answer(first, ok(None));
            self.check("a late answer does nothing", !late, late);
            hand.answer(ask, answer);
            self.said_that("a confirm is answered", "sure", |v| *v == json!(want))
                .await;
        }
        for (answer, want) in [
            (ok(Some("Žofia")), json!("Žofia")),
            (ok(Some("")), json!("")),
            (Answer::Cancel, Value::Null),
        ] {
            self.tap(&mut hand, PROMPT_AT);
            let ask = self.asks(&hand, prompt()).await;
            hand.answer(ask, answer);
            self.said_that("a prompt is answered", "name", |v| *v == want)
                .await;
        }
        // The view goes away: the page does not wait for nobody.
        self.tap(&mut hand, CONFIRM_AT);
        self.asks(&hand, Question::confirm("Naozaj?")).await;
        let before = self.server.said.all("sure").len();
        hand.given_back();
        self.count("sure", before + 1, "a closed view cancels the question")
            .await;
        // With no view nobody is asked.
        let (id, page) = self.stored(item).await?;
        self.web
            .load(id, &page, Why::Clicked)
            .map_err(|e| e.text())?;
        let (x, y) = CONFIRM_AT;
        let given = self.web.input(id, Input::Click { x, y, count: 1 });
        self.check("a click with no view", given.is_ok(), given);
        self.count("sure", before + 2, "with no view it is cancelled at once")
            .await;
        let last = self.server.said.all("sure").pop();
        self.check("and that is a no", last == Some(json!(false)), last);
        // A question open while the page is loaded again.
        let mut hand = self.view(item).await?;
        self.tap(&mut hand, CONFIRM_AT);
        self.asks(&hand, Question::confirm("Naozaj?")).await;
        self.give(&mut hand, Input::Reload);
        let over = hand.question().is_none();
        self.check("a reload ends the question", over, over);
        sleep(Duration::from_secs(3)).await;
        self.tap(&mut hand, ALERT_AT);
        let ask = self.asks(&hand, Question::alert("Dobrý deň")).await;
        self.check("the page asks after a reload", ask > 0, ask);
        hand.answer(ask, ok(None));
        Ok(())
    }

    /// What is in the folder of the given files.
    fn given(&self) -> Vec<PathBuf> {
        let all = std::fs::read_dir(&self.uploads).into_iter().flatten();
        all.flatten().map(|f| f.path()).collect()
    }

    /// Give the page's question `ask` these files, as the dashboard does.
    async fn upload(&mut self, id: i64, ask: u64, files: &[(&str, &str)]) -> Vec<u32> {
        let mut numbers = Vec::new();
        for (name, text) in files {
            let slot = match self.web.file_slot(id, ask, name) {
                Ok(slot) => slot,
                Err(e) => {
                    self.check("a place for a file", false, e);
                    break;
                }
            };
            let made = slot.create().await.map(drop);
            let made = made.and_then(|()| std::fs::write(&slot.path, text));
            self.check("a file is written", made.is_ok(), made);
            let came = self.web.file_came(id, ask, &slot);
            self.check("a file came", came, came);
            numbers.push(slot.number);
        }
        numbers
    }

    async fn files(&mut self, item: i64, id: i64) -> Result<(), String> {
        let mut hand = self.view(item).await?;
        self.tap(&mut hand, ONE_AT);
        let one = Question::file(false, [".txt", ".png"]);
        let ask = self.asks(&hand, one.clone()).await;
        let numbers = self.upload(id, ask, &[("Môj text.TXT", "ahoj")]).await;
        let given = hand.answer_files(ask, &numbers);
        self.check("a file is given", given, given);
        let want = json!([["subor-1.txt", 4, "ahoj"]]);
        self.said_that("the page reads its file", "one", |v| *v == want)
            .await;
        self.tap(&mut hand, MANY_AT);
        let any = || Question::file(true, Vec::<String>::new());
        let ask = self.asks(&hand, any()).await;
        let numbers = self.upload(id, ask, &[("a.txt", "a"), ("b", "bb")]).await;
        hand.answer_files(ask, &numbers);
        let want = json!([["subor-1.txt", 1, "a"], ["subor-2", 2, "bb"]]);
        self.said_that("the page reads two files", "many", |v| *v == want)
            .await;
        // Closed with none, by hand and with the view; the field opens again.
        self.tap(&mut hand, MANY_AT);
        let ask = self.asks(&hand, any()).await;
        hand.answer(ask, Answer::Cancel);
        self.said_that("no file is chosen", "many", |v| v == "cancel")
            .await;
        self.tap(&mut hand, ONE_AT);
        self.asks(&hand, one).await;
        hand.given_back();
        self.said_that("a closed view gives no file", "one", |v| v == "cancel")
            .await;
        let kept = self.given().len();
        self.check(
            "the given files stay while the page is open",
            kept == 2,
            kept,
        );
        Ok(())
    }

    /// Wait until the page said `kind` `want` times.
    async fn count(&mut self, kind: &str, want: usize, what: &str) {
        let mut seen = 0;
        for _ in 0..200 {
            seen = self.server.said.all(kind).len();
            if seen >= want {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        self.check(what, seen == want, seen);
    }

    async fn dragging(&mut self, item: i64) -> Result<(), String> {
        let mut hand = self.view(item).await?;
        self.give(&mut hand, press(SLIDER_AT));
        let y = SLIDER_AT.1;
        for x in (SLIDER_AT.0..=SLIDER_MIDDLE).step_by(70) {
            self.give(&mut hand, Input::Move { x, y });
        }
        sleep(Duration::from_millis(500)).await;
        let early = self.server.said.all("slid");
        self.check("a held slider is not let go", early.is_empty(), early);
        let x = SLIDER_MIDDLE;
        self.give(&mut hand, Input::Release { x, y });
        let middle = |v: &Value| v.as_i64().is_some_and(|v| (45..=55).contains(&v));
        self.said_that("a slider is dragged to its middle", "slid", middle)
            .await;
        // The view goes away with the button held.
        self.give(&mut hand, press((SLIDER_MIDDLE, y)));
        self.give(&mut hand, Input::Move { x: 1090, y });
        drop(hand);
        let end = |v: &Value| v.as_i64().is_some_and(|v| v >= 95);
        self.said_that("a closed view lets the slider go", "slid", end)
            .await;
        Ok(())
    }
}
