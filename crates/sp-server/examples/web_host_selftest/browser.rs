//! What a whole browser does beyond clicking and typing (#415 phase 3), with
//! `browser.html`.

use std::time::Duration;

use serde_json::Value;
use sp_server::presentation::store;
use sp_server::web_host::client::InHand;
use sp_server::web_host::stored;
use sp_web::protocol::Input;
use tokio::time::sleep;

use super::Test;

/// On the page's slider: its left end and its middle.
const SLIDER_AT: (i32, i32) = (110, 120);
const SLIDER_MIDDLE: i32 = 600;

fn press((x, y): (i32, i32)) -> Input {
    Input::Press { x, y, count: 1 }
}

impl Test {
    /// A view of page `id` of item `item`, opened by a click.
    async fn view(&self, item: i64) -> Result<InHand, String> {
        let found = stored::of_item(&self.pool, self.presentation, item).await;
        let (id, page) = found.map_err(|e| e.to_string())?.ok_or("no page")?;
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
