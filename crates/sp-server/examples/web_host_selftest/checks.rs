//! What is done with the pages, and what must be true.

use std::cell::Cell;
use std::fmt::Debug;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use sp_core::web_page::{WebPage, WebPageError};
use sp_server::presentation::store;
use sp_server::web_host::client::{self, HostState};
use sp_server::web_host::client_win::Launcher;
use sp_server::web_host::feed::Feed;
use sp_server::web_host::launch::{Files, pipe_name};
use sp_server::web_host::pages::{Failure, PageStatus, State, Why};
use sp_server::web_host::picture::Reader;
use sp_server::web_host::view::{Eyes, LAN, newest};
use sp_server::web_host::{WebHost, stored};
use sp_web::bundle::HOST_EXE;
use sp_web::protocol::{Input, Key};
use sp_web::roles::ProcessInfo;
use sp_web::switches::Gpu;
use sp_web::win::{processes, sockets, token};
use sqlx::SqlitePool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use tokio::time::sleep;

use crate::live;
use crate::network::{Net, unasked};
use crate::picture::Eye;
use crate::server::{Server, Trap};

#[path = "browser.rs"]
mod browser;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BLUE: [u8; 3] = [0x20, 0x60, 0xc0];
const GREEN: [u8; 3] = [0x00, 0xa0, 0x40];
const LIST: [u8; 3] = [0xff, 0x00, 0xff];
/// On the form's text field, its list, under the list, and beside them.
const TEXT_AT: (i32, i32) = (200, 120);
const LIST_AT: (i32, i32) = (200, 220);
const UNDER_LIST: (u32, u32) = (200, 280);
const BESIDE: (u32, u32) = (1500, 800);
const TYPED: &str = "Ľúbezný kôň: ľščťžýáíéúäôňďĺŕ";

struct Args {
    dll: PathBuf,
    tools: PathBuf,
    out: PathBuf,
}

fn args() -> Result<Args, String> {
    let all: Vec<String> = std::env::args().collect();
    let of = |name: &str| {
        let at = all.iter().position(|a| a == name);
        let value = at.and_then(|i| all.get(i + 1)).map(PathBuf::from);
        value.ok_or_else(|| format!("{name} <path> is missing"))
    };
    Ok(Args {
        dll: of("--dll")?,
        tools: of("--tools")?,
        out: of("--out")?,
    })
}

struct Test {
    web: Arc<WebHost>,
    pool: SqlitePool,
    presentation: i64,
    server: Server,
    trap: Trap,
    failed: Vec<String>,
    /// The host was seen to wait after a failure.
    waited: Cell<bool>,
    eye: Eye,
    /// Where the files given to pages are.
    uploads: PathBuf,
}

fn close(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4)
}

/// The host's processes. `tasklist` rather than the starter's own handle, so
/// that one outside the job would be seen too.
fn hosts() -> Result<Vec<ProcessInfo>, String> {
    let out = Command::new("tasklist")
        .args(["/FO", "CSV", "/NH", "/FI"])
        .arg(format!("IMAGENAME eq {HOST_EXE}"))
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("tasklist: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let pids = text.lines().filter(|l| l.contains(HOST_EXE));
    let pids = pids.filter_map(|l| l.split('"').nth(3)?.parse().ok());
    // One that ended meanwhile is no more to describe.
    Ok(pids.filter_map(|p| processes::describe(p).ok()).collect())
}

impl Test {
    fn check(&mut self, what: &str, ok: bool, seen: impl Debug) {
        println!("{} {what}: {seen:?}", if ok { "ok  " } else { "FAIL" });
        if !ok {
            self.failed.push(what.to_string());
        }
    }

    fn url(&self, host: &str, path: &str) -> String {
        format!("http://{host}:{}{path}", self.server.port)
    }

    fn page(&self, id: i64) -> Option<PageStatus> {
        self.web.status().pages.into_iter().find(|p| p.id == id)
    }

    /// Wait until page `id` is in a state that `fits`; the last one seen.
    async fn state(&self, id: i64, fits: impl Fn(&PageStatus) -> bool) -> (bool, Option<State>) {
        for _ in 0..900 {
            if matches!(self.web.status().host, HostState::Waiting { .. }) {
                self.waited.set(true);
            }
            if self.page(id).is_some_and(|p| fits(&p)) {
                return (true, self.page(id).map(|p| p.state));
            }
            sleep(Duration::from_millis(100)).await;
        }
        println!("     the host: {:?}", self.web.status().host);
        (false, self.page(id).map(|p| p.state))
    }

    /// Add a page to the presentation: its item and its id.
    async fn add(&self, url: &str) -> Result<(i64, i64), String> {
        self.add_page(&WebPage {
            url: url.to_string(),
            ..WebPage::default()
        })
        .await
    }

    async fn add_page(&self, page: &WebPage) -> Result<(i64, i64), String> {
        let added = store::add_web_page(&self.pool, self.presentation, "t", page, 0).await;
        let (item, _) = added.map_err(|e| e.to_string())?;
        let found = stored::of_item(&self.pool, self.presentation, item).await;
        let (id, _) = found.map_err(|e| e.to_string())?.ok_or("no page")?;
        Ok((item, id))
    }

    async fn show(&self, item: i64) -> Result<Arc<Feed>, String> {
        let live = self.web.page_live(&self.pool, self.presentation, item);
        let feed = live.await.map_err(|e| e.to_string())?;
        // As the dashboard does before it clicks in the page.
        let found = stored::of_item(&self.pool, self.presentation, item).await;
        let (id, page) = found.map_err(|e| e.to_string())?.ok_or("no page")?;
        let open = self.web.load(id, &page, Why::Clicked);
        open.map_err(|e| e.text().to_string())?;
        Ok(feed)
    }

    /// Show a page and wait until it is there.
    async fn open(&mut self, url: &str) -> Result<(i64, i64, Arc<Feed>), String> {
        self.open_page(&WebPage {
            url: url.to_string(),
            ..WebPage::default()
        })
        .await
    }

    async fn open_page(&mut self, page: &WebPage) -> Result<(i64, i64, Arc<Feed>), String> {
        let (item, id) = self.add_page(page).await?;
        let feed = self.show(item).await?;
        let ready = |p: &PageStatus| matches!(p.state, State::Ready { .. });
        let (ok, state) = self.state(id, ready).await;
        self.check(&format!("a page is there: {}", page.url), ok, state);
        if !ok {
            return Err(self.failed.join("; "));
        }
        Ok((item, id, feed))
    }

    /// Close every page; the host ends then.
    async fn close_all(&mut self) -> Result<(), String> {
        for table in ["presentation_items", "web_pages"] {
            let sql = sqlx::AssertSqlSafe(format!("DELETE FROM {table}"));
            let gone = sqlx::query(sql).execute(&self.pool).await;
            gone.map_err(|e| e.to_string())?;
        }
        for _ in 0..300 {
            if self.web.status().host == HostState::Off {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
        let host = self.web.status().host;
        self.check(
            "the host ends with its last page",
            host == HostState::Off,
            host,
        );
        // Windows lists a process of a closed job for a moment longer.
        let mut left = hosts()?;
        for _ in 0..50 {
            if left.is_empty() {
                break;
            }
            sleep(Duration::from_millis(100)).await;
            left = hosts()?;
        }
        self.check("none of its processes is left", left.is_empty(), left);
        Ok(())
    }

    fn click(&mut self, id: i64, (x, y): (i32, i32)) {
        self.input(id, Input::Click { x, y, count: 1 });
    }

    fn input(&mut self, id: i64, input: Input) {
        if let Err(e) = self.web.input(id, input.clone()) {
            self.check(&format!("{input:?} is taken"), false, e);
        }
    }

    /// Wait until the picture has `want` at `at`.
    async fn colour(&mut self, what: &str, feed: &Feed, (x, y): (u32, u32), want: [u8; 3]) {
        let mut seen = Err("no picture came".to_string());
        for _ in 0..100 {
            if let Some(shown) = feed.shown() {
                seen = self.eye.pixel(&shown, x, y);
            }
            if seen.as_ref().is_ok_and(|c| close(*c, want)) {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
        let ok = seen.as_ref().is_ok_and(|c| close(*c, want));
        self.check(what, ok, seen);
    }

    async fn said(&mut self, what: &str, kind: &str, want: serde_json::Value) {
        let (ok, seen) = self.server.said.until(kind, &want).await;
        self.check(what, ok, seen);
    }

    async fn using_a_page(&mut self) -> Result<(), String> {
        let (item, id, feed) = self.open(&self.url("page.test", "/form")).await?;
        self.colour("the page is in the picture", &feed, BESIDE, BLUE)
            .await;
        let size = feed.shown().map(|s| (s.textures.width, s.textures.height));
        self.check("the picture's size", size == Some((1920, 1080)), size);
        let all = hosts()?;
        let roles: Vec<_> = all.iter().map(|p| p.role.as_str()).collect();
        let whole = roles.contains(&"browser") && roles.contains(&"renderer");
        self.check("the browser and a renderer run", whole, &roles);
        let raised: Vec<_> = all
            .iter()
            .filter(|p| p.elevated || p.integrity == "high" || p.priority != "below normal")
            .collect();
        self.check("none is elevated or loud", raised.is_empty(), raised);

        let (x, y) = (BESIDE.0 as i32, BESIDE.1 as i32);
        self.click(id, (x, y));
        self.input(id, Input::Click { x, y, count: 2 });
        self.said("a double click is one", "double", json!([x, y]))
            .await;
        for key in ["f", "K"] {
            self.input(id, Input::Text { text: key.into() });
            self.said("a letter is a key for the page", "key", json!(key))
                .await;
        }

        self.click(id, TEXT_AT);
        self.said("a click lands", "click", json!([TEXT_AT.0, TEXT_AT.1]))
            .await;
        let text = TYPED.to_string();
        self.input(id, Input::Text { text });
        self.said("Slovak text arrives", "typed", json!(TYPED))
            .await;
        self.input(
            id,
            Input::Key {
                key: Key::Backspace,
            },
        );
        let shorter: String = TYPED.chars().take(TYPED.chars().count() - 1).collect();
        self.said("a key works", "typed", json!(shorter)).await;
        // Letters go as keys, the rest as finished text: the order stays.
        for letter in "aľBž1.x".chars() {
            let text = letter.to_string();
            self.input(id, Input::Text { text });
        }
        let whole = format!("{shorter}aľBž1.x");
        self.said("typing one by one keeps the order", "typed", json!(whole))
            .await;

        self.colour("under the closed list", &feed, UNDER_LIST, BLUE)
            .await;
        self.click(id, LIST_AT);
        self.said("the page opened its list", "open", json!(true))
            .await;
        self.colour("the open list is in the picture", &feed, UNDER_LIST, LIST)
            .await;
        self.input(id, Input::Key { key: Key::Down });
        self.input(id, Input::Key { key: Key::Enter });
        self.said("a line of the list is chosen", "chosen", json!("two"))
            .await;
        self.colour("the list is gone again", &feed, UNDER_LIST, BLUE)
            .await;

        let zoomed = WebPage {
            url: self.url("page.test", "/form"),
            zoom_percent: 200,
            ..WebPage::default()
        };
        let set = store::set_web_page(&self.pool, self.presentation, item, &zoomed).await;
        set.map_err(|e| e.to_string())?;
        self.said("the zoom is applied", "size", json!([960, 540, 2]))
            .await;
        self.click(id, (1500, 800));
        self.said(
            "a click lands on the zoomed page",
            "click",
            json!([750, 400]),
        )
        .await;
        self.colour("the zoomed page is drawn", &feed, (300, 600), BLUE)
            .await;
        // Weaker than the page's own rule but for its place after it.
        let dressed = WebPage {
            css: "body { background: #00a040; }".to_string(),
            ..zoomed.clone()
        };
        let set = store::set_web_page(&self.pool, self.presentation, item, &dressed).await;
        set.map_err(|e| e.to_string())?;
        self.colour("the operator's CSS is applied", &feed, (300, 600), GREEN)
            .await;
        self.server.said.clear();
        self.input(id, Input::Reload);
        self.said("it is loaded again", "size", json!([960, 540, 2]))
            .await;
        self.colour("with its CSS", &feed, (300, 600), GREEN).await;
        let set = store::set_web_page(&self.pool, self.presentation, item, &zoomed).await;
        set.map_err(|e| e.to_string())?;
        self.colour("the CSS is taken away", &feed, (300, 600), BLUE)
            .await;
        let size = feed.shown().map(|s| (s.textures.width, s.textures.height));
        self.check(
            "its picture has the same size",
            size == Some((1920, 1080)),
            size,
        );
        Ok(())
    }

    async fn cookies(&mut self) -> Result<(), String> {
        let before = self.web.status().starts;
        self.server.said.clear();
        self.open(&self.url("page.test", "/form")).await?;
        self.said(
            "the login is kept over the host's end",
            "cookie",
            json!("kept=yes"),
        )
        .await;
        let starts = self.web.status().starts;
        self.check("it was a new host", starts == before + 1, (before, starts));
        let waited = self.waited.get();
        self.check("which started at once", !waited, waited);
        Ok(())
    }

    async fn crashes(&mut self) -> Result<(), String> {
        let (_, id, feed) = self.open(&self.url("other.test", "/form")).await?;
        self.colour("it is shown", &feed, BESIDE, BLUE).await;
        let starts = self.web.status().starts;
        for p in hosts()?.iter().filter(|p| p.role == "renderer") {
            processes::kill(p.pid)?;
        }
        let again = |p: &PageStatus| p.crashes > 0 && matches!(p.state, State::Ready { .. });
        let (ok, state) = self.state(id, again).await;
        self.check("a page whose process was killed comes back", ok, state);
        let same = self.web.status().starts;
        self.check("in the same host", same == starts, (starts, same));
        for p in hosts()?.iter().filter(|p| p.role == "browser") {
            processes::kill(p.pid)?;
        }
        for _ in 0..600 {
            if self.web.status().starts > starts {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
        let ready = |p: &PageStatus| matches!(p.state, State::Ready { .. });
        let (ok, state) = self.state(id, ready).await;
        self.check("a killed host is started again with its page", ok, state);
        let next = self.web.status().starts;
        self.check("by a new host", next == starts + 1, (starts, next));
        self.colour("and is shown again", &feed, BESIDE, BLUE).await;
        Ok(())
    }

    async fn sound(&mut self) -> Result<(), String> {
        let (.., feed) = self.open(&self.url("page.test", "/tone")).await?;
        sleep(Duration::from_secs(2)).await;
        feed.take_sound();
        let mut samples = Vec::new();
        for _ in 0..8 {
            sleep(Duration::from_millis(250)).await;
            samples.extend(feed.take_sound().into_iter().flat_map(|(_, s)| s));
        }
        // Two seconds of 48 kHz stereo, as exactly as a busy runner allows.
        let seconds = samples.len() as f64 / 96_000.0;
        self.check("the sound runs", (1.5..2.5).contains(&seconds), seconds);
        let loudest = |side: usize| {
            let side = samples.iter().skip(side).step_by(2);
            side.fold(0.0f32, |m, s| m.max(s.abs()))
        };
        let peaks = (loudest(0), loudest(1));
        let right = |p: f32| (0.45..0.55).contains(&p);
        self.check(
            "both sides are heard",
            right(peaks.0) && right(peaks.1),
            peaks,
        );
        Ok(())
    }

    /// The page as the program gets it: pictures and sound of one moment
    /// leave together.
    async fn live(&mut self) -> Result<(), String> {
        let (.., feed) = self.open(&self.url("page.test", "/beat")).await?;
        sleep(Duration::from_secs(3)).await;
        let slots = tokio::task::spawn_blocking(move || live::play(feed, 300)).await;
        let (slots, late) = slots.map_err(|e| e.to_string())??;
        self.check("no slot of 300 found nothing ready", late == 0, late);
        // After its first second, where the sound begins.
        let slots = &slots[30..];
        let loud = |s: &live::Slot| s.peak > 0.25;
        let turns = |on: &dyn Fn(&live::Slot) -> bool| -> Vec<usize> {
            let pairs = slots.windows(2).enumerate();
            pairs
                .filter(|(_, w)| !on(&w[0]) && on(&w[1]))
                .map(|(n, _)| n)
                .collect()
        };
        let (white, sound) = (turns(&|s| s.light > 128), turns(&loud));
        self.check("it turns white every second", white.len() >= 7, &white);
        self.check("and sounds every second", sound.len() >= 7, &sound);
        // How many slots the sound comes after its picture.
        let mut apart: Vec<i64> = white
            .iter()
            .filter_map(|w| {
                let near = sound.iter().map(|s| *s as i64 - *w as i64);
                near.min_by_key(|d| d.abs())
            })
            .collect();
        apart.sort_unstable();
        let middle = apart.get(apart.len() / 2).copied();
        // This page is drawn by the runner's processor; a slot is 33 ms.
        let together = middle.is_some_and(|d| d.abs() <= 3);
        self.check("picture and sound go together (slots)", together, &apart);
        Ok(())
    }

    /// Each slot takes the page's newest picture: from slot to slot the program
    /// goes on by as many pictures as the page painted between two slots,
    /// however evenly the runner's processor paints them.
    ///
    /// That is told by the page's own count of what it drew, so it holds only
    /// while Chromium hands over every picture drawn. A busy runner's does not
    /// (487 drawn, 392 came): such a play says nothing, and there is another.
    /// The page is small, so that a runner without a graphics card keeps up: at
    /// 1920x1080 two runs in a row had no play that said anything (28.12.2026).
    async fn even(&mut self) -> Result<(), String> {
        let page = WebPage {
            url: self.url("page.test", "/count"),
            width: 640,
            height: 360,
            ..WebPage::default()
        };
        let (.., feed) = self.open_page(&page).await?;
        sleep(Duration::from_secs(3)).await;
        for left in (0..3).rev() {
            if self.even_play(feed.clone(), left == 0).await? {
                break;
            }
        }
        Ok(())
    }

    /// One play of [`Self::even`]; `false` when it says nothing and is not
    /// the `last`, which is judged as it is.
    async fn even_play(&mut self, feed: Arc<Feed>, last: bool) -> Result<bool, String> {
        let slots = tokio::task::spawn_blocking(move || live::play(feed, 300)).await;
        let (slots, late) = slots.map_err(|e| e.to_string())??;
        self.check("no slot of a fast page is late", late == 0, late);
        // The page's step of the luma: 36 of 255, in the limited range 30.9.
        let light = |s: &live::Slot| (f64::from(s.light.saturating_sub(16)) / 30.9).round() as u64;
        let steps = |of: &dyn Fn(&live::Slot) -> u64| -> Vec<u64> {
            let pairs = slots[30..].windows(2);
            pairs.map(|w| (of(&w[1]) + 8 - of(&w[0]) % 8) % 8).collect()
        };
        let (shown, painted) = (steps(&light), steps(&|s| s.painted));
        let count = |steps: &[u64]| {
            let of = |n| steps.iter().filter(|s| **s == n).count();
            (0..8).map(of).collect::<Vec<_>>()
        };
        println!(
            "     steps of 0 to 7 pictures: painted {:?}, shown {:?}",
            count(&painted),
            count(&shown)
        );
        let (drawn, came) = (shown.iter().sum::<u64>(), painted.iter().sum::<u64>());
        if drawn.abs_diff(came) > 20 && !last {
            println!("     {drawn} drawn, {came} came: played again");
            return Ok(false);
        }
        // A picture is shown as many slots later as the sound waits.
        let same = |wait: usize| {
            let pairs = shown[wait..].iter().zip(&painted);
            pairs.filter(|(a, b)| a == b).count()
        };
        let best = (0..20).map(|wait| (same(wait), wait)).max();
        let (same, wait) = best.unwrap_or_default();
        self.check(
            "the program goes on as the page paints (of 269 slots, slots later)",
            same >= 180,
            (same, wait),
        );
        Ok(true)
    }

    /// An address that brings no page: said so, and never shown as one.
    async fn no_page(&mut self) -> Result<(), String> {
        let not_a_page = |p: &PageStatus| p.state == State::Failed(Failure::NotAPage);
        for path in ["/file", "/nothing"] {
            let (item, id) = self.add(&self.url("page.test", path)).await?;
            self.show(item).await?;
            let (ok, state) = self.state(id, not_a_page).await;
            self.check(&format!("{path} is no page"), ok, state);

            let (item, id, feed) = self.open(&self.url("page.test", "/form")).await?;
            let new = WebPage {
                url: self.url("page.test", path),
                ..WebPage::default()
            };
            let set = store::set_web_page(&self.pool, self.presentation, item, &new).await;
            set.map_err(|e| e.to_string())?;
            let (ok, state) = self.state(id, not_a_page).await;
            self.check(&format!("nor a page changed to {path}"), ok, state);
            let (_, program, open) = self.seen(&feed, 5).await;
            let held = program.is_empty() && !open;
            self.check("the page before it is not shown again", held, program);
            let state = self.page(id).map(|p| p.state);
            let still = state == Some(State::Failed(Failure::NotAPage));
            self.check("and it stays said", still, state);
        }
        Ok(())
    }

    /// The operator's view: from a click to the packed picture of what it did.
    async fn hand(&mut self) -> Result<(), String> {
        let (_, id, feed) = self.open(&self.url("page.test", "/press")).await?;
        // The browser drops what comes before the page's first picture.
        for n in 0..20 {
            self.input(id, Input::Move { x: 319 - n, y: 200 });
            sleep(Duration::from_millis(50)).await;
        }
        self.said("the mouse goes over the page", "moved", json!([300, 200]))
            .await;
        let eyes = Eyes::open(|| Box::new(Reader::default()));
        let (mut drawn, mut packed) = (Vec::new(), Vec::new());
        for _ in 0..20 {
            sleep(Duration::from_millis(200)).await;
            let before = feed.counts().pictures;
            let start = Instant::now();
            self.click(id, (300, 200));
            while feed.counts().pictures == before && start.elapsed() < Duration::from_secs(5) {
                sleep(Duration::from_millis(1)).await;
            }
            drawn.push(start.elapsed().as_millis() as u64);
            let start = Instant::now();
            let (which, shown) = newest(&feed).ok_or("no picture")?;
            if eyes.look(which, shown, LAN).await.is_some() {
                packed.push(start.elapsed().as_millis() as u64);
            }
        }
        drawn.sort_unstable();
        packed.sort_unstable();
        // Drawn by the runner's processor.
        let soon = drawn[10] < 250;
        self.check("a click is drawn soon (ms)", soon, &drawn);
        // This is a build without optimisation: only that it comes.
        self.check("and packed (ms)", packed.len() == 20, &packed);
        Ok(())
    }

    /// What the program would get of `url` in the next `seconds`: the colours
    /// seen beside the form, each once in a row, and whether it is open.
    async fn seen(&mut self, feed: &Feed, seconds: u64) -> (Vec<[u8; 3]>, Vec<[u8; 3]>, bool) {
        let (mut painted, mut program) = (Vec::new(), Vec::new());
        let end = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < end {
            for (shown, seen) in [
                (feed.shown(), &mut painted),
                (feed.for_program(), &mut program),
            ] {
                let colour = shown.and_then(|s| self.eye.pixel(&s, BESIDE.0, BESIDE.1).ok());
                if let Some(colour) = colour
                    && seen.last() != Some(&colour)
                {
                    seen.push(colour);
                }
            }
            sleep(Duration::from_millis(20)).await;
        }
        (painted, program, feed.is_open())
    }

    /// What CEF paints while nothing of the page is there, and that the
    /// program gets none of it.
    async fn slow_and_refused(&mut self) -> Result<(), String> {
        let (item, _) = self.add(&self.url("page.test", "/silent")).await?;
        let feed = self.show(item).await?;
        let (painted, program, open) = self.seen(&feed, 9).await;
        println!("     a silent server: CEF painted {painted:?}");
        let held = program.is_empty() && !open;
        self.check("a silent server puts nothing on the program", held, program);

        // Nothing listens there: refused, tried again, refused.
        let (item, id) = self.add("http://page.test:18080/").await?;
        let feed = self.show(item).await?;
        let (painted, program, open) = self.seen(&feed, 9).await;
        println!("     a refused one: CEF painted {painted:?}");
        let held = program.is_empty() && !open;
        self.check("nor does a refused one", held, program);
        // Its address corrected, Chromium's error page is not seen before it.
        let good = WebPage {
            url: self.url("page.test", "/waiting"),
            ..WebPage::default()
        };
        let set = store::set_web_page(&self.pool, self.presentation, item, &good).await;
        set.map_err(|e| e.to_string())?;
        let (painted, program, _) = self.seen(&feed, 12).await;
        println!("     then a good one: CEF painted {painted:?}");
        let only = program.len() == 1 && close(program[0], BLUE);
        self.check("after it only the page is seen", only, program);
        let state = self.page(id).map(|p| p.state);
        let loading = state == Some(State::Loading);
        self.check("shown before its end, which never comes", loading, state);

        // A live page that goes on loading for more than a minute.
        let (item, id) = self.add(&self.url("page.test", "/endless")).await?;
        let feed = self.show(item).await?;
        sleep(Duration::from_secs(8)).await;
        self.colour(
            "a page that never ends loading is shown",
            &feed,
            BESIDE,
            BLUE,
        )
        .await;
        let (_, program, open) = self.seen(&feed, 65).await;
        let stays = open && program.len() == 1 && close(program[0], BLUE);
        self.check("and stays for more than a minute", stays, program);
        let state = self.page(id).map(|p| p.state);
        self.check("still loading", state == Some(State::Loading), state);
        Ok(())
    }

    /// Show `url` and expect that it is refused.
    async fn refused(
        &mut self,
        what: &str,
        url: &str,
        fits: impl Fn(Failure) -> bool,
    ) -> Result<(), String> {
        let before = self.trap.hits();
        let (item, id) = self.add(url).await?;
        self.show(item).await?;
        let failed = |p: &PageStatus| matches!(p.state, State::Failed(why) if fits(why));
        let (ok, state) = self.state(id, failed).await;
        self.check(what, ok, state);
        let hits = self.trap.hits() - before;
        self.check(&format!("{what}: nothing reached this PC"), hits == 0, hits);
        Ok(())
    }

    async fn network(&mut self) -> Result<(), String> {
        let other = self.url("other.test", "/form");
        self.server.said.clear();
        self.open(&self.url("page.test", &format!("/to?u={other}")))
            .await?;
        let host = json!(format!("other.test:{}", self.server.port));
        self.said("a redirect is followed", "host", host).await;
        let trap = self.trap.port;
        let to = |host: &str| format!("/to?u=http://{host}:{trap}/");
        let this_pc = |why| why == Failure::Address(WebPageError::ThisPc);
        for host in ["trap.test", "127.0.0.1", "localhost"] {
            let url = self.url("page.test", &to(host));
            self.refused(&format!("a redirect to {host} is refused"), &url, this_pc)
                .await?;
        }
        // A program on this PC, named outright by a page's own address.
        self.server.said.clear();
        self.open(&self.url("127.0.0.1", "/form")).await?;
        let host = json!(format!("127.0.0.1:{}", self.server.port));
        self.said("a program on this PC is shown", "host", host)
            .await;
        let url = self.url("127.0.0.1", &to("127.0.0.1"));
        self.refused("its redirect to another port is refused", &url, this_pc)
            .await?;

        // The name leads to this PC only when the browser looks.
        let url = format!("http://rebind.test:{trap}/");
        self.refused("a name that changes its mind is refused", &url, |_| true)
            .await?;

        let names = [
            "trap.test",
            "127.0.0.1",
            "localhost",
            "a.localhost",
            "rebind.test",
        ];
        let targets: Vec<String> = names.iter().map(|n| format!("{n}:{trap}")).collect();
        let before = self.trap.hits();
        self.server.said.clear();
        self.open(&self.url("page.test", &format!("/reach?hosts={}", targets.join(","))))
            .await?;
        for _ in 0..1800 {
            if !self.server.said.all("done").is_empty() {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
        let tried = self.server.said.all("reach");
        self.check(
            "every way was tried",
            tried.len() == names.len() * 5,
            &tried,
        );
        let own = self.server.said.all("own");
        self.check("a page's own WebSocket works", own == [json!("hello")], own);
        let hits = self.trap.hits() - before;
        self.check("no part of a page reached this PC", hits == 0, hits);
        self.stranger().await
    }

    /// This program is no browser: SongPlayer's proxy does not serve it.
    async fn stranger(&mut self) -> Result<(), String> {
        let mut ports = sockets::listening(std::process::id())?;
        ports.retain(|p| ![self.server.port, self.trap.port].contains(p));
        self.check("the proxy listens", ports.len() == 1, &ports);
        let server = format!("page.test:{}", self.server.port);
        let ask = format!("CONNECT {server} HTTP/1.1\r\nHost: {server}\r\n\r\n");
        for port in ports {
            let stream = TcpStream::connect(("127.0.0.1", port)).await;
            let mut stream = stream.map_err(|e| format!("the proxy: {e}"))?;
            // It may be closed before all is sent, or while it is read.
            let _ = stream.write_all(ask.as_bytes()).await;
            let mut head = [0; 64];
            let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut head));
            let got = read.await.map(|r| r.unwrap_or(0));
            self.check("another program gets no answer", got == Ok(0), got);
        }
        Ok(())
    }
}

async fn started(
    args: &Args,
    gpu: Gpu,
) -> Result<(Test, broadcast::Sender<()>, tokio::task::JoinHandle<()>), String> {
    let pool = sp_server::db::create_memory_pool()
        .await
        .map_err(|e| e.to_string())?;
    sp_server::db::run_migrations(&pool)
        .await
        .map_err(|e| e.to_string())?;
    let presentation = store::create(&pool, "selftest")
        .await
        .map_err(|e| e.to_string())?;
    let files = Files {
        dll: args.dll.clone(),
        gpu,
        ..Files::new(Path::new("MediaPlayer.exe"), args.tools.clone(), &args.out)
    };
    let web = Arc::<WebHost>::default();
    let uploads = std::path::absolute(&files.uploads).map_err(|e| e.to_string())?;
    web.files_in(uploads.clone());
    let (end, shutdown) = broadcast::channel(1);
    let task = tokio::spawn(client::run(
        web.clone(),
        pool.clone(),
        &Net,
        Launcher::new(files),
        shutdown,
    ));
    let test = Test {
        web,
        pool,
        presentation,
        server: Server::start().await?,
        trap: Trap::start().await?,
        failed: Vec::new(),
        waited: Cell::new(false),
        eye: Eye::default(),
        uploads,
    };
    Ok((test, end, task))
}

async fn prepared() -> Result<(), String> {
    for name in ["page.test", "other.test", "rebind.test", "trap.test"] {
        let found = tokio::net::lookup_host((name, 80)).await;
        let mut found = found.map_err(|e| format!("{name} is not in `hosts`: {e}"))?;
        if !found.any(|a| a.ip().is_loopback()) {
            return Err(format!("{name} does not lead to 127.0.0.1"));
        }
    }
    let left = hosts()?;
    if !left.is_empty() {
        return Err(format!("a host runs already: {left:?}"));
    }
    Ok(())
}

pub async fn run() -> Result<(), String> {
    let args = args()?;
    if args.out.exists() {
        return Err(format!("{} exists: give a new folder", args.out.display()));
    }
    prepared().await?;
    // The runner's account is an admin, as SongPlayer on its PC is.
    let admin = token::am_admin()?;

    println!("---- pictures in textures");
    let (mut t, end, task) = started(&args, Gpu::Warp).await?;
    t.check("the starter is elevated", admin, admin);
    t.using_a_page().await?;
    t.close_all().await?;
    t.cookies().await?;
    t.crashes().await?;
    t.sound().await?;
    t.live().await?;
    t.hand().await?;
    t.even().await?;
    t.whole_browser().await?;
    t.no_page().await?;
    t.slow_and_refused().await?;
    t.network().await?;
    let mut failed = std::mem::take(&mut t.failed);

    println!("---- the end of SongPlayer");
    let _ = end.send(());
    let ended = tokio::time::timeout(Duration::from_secs(20), task).await;
    t.check("the client ends", matches!(ended, Ok(Ok(()))), &ended);
    let left = hosts()?;
    t.check("no process is left", left.is_empty(), left);
    let mut pipes = (1..=t.web.status().starts + 1).map(|n| pipe_name(std::process::id(), n));
    let pipe = pipes.find(|p| std::fs::metadata(p).is_ok());
    t.check("no pipe is left", pipe.is_none(), pipe);
    failed.append(&mut t.failed);

    println!("---- pictures in memory");
    let (mut t, end, task) = started(&args, Gpu::Off).await?;
    let (_, id, feed) = t.open(&t.url("page.test", "/form")).await?;
    t.colour("the page is in the picture", &feed, BESIDE, BLUE)
        .await;
    t.click(id, LIST_AT);
    t.said("the page opened its list", "open", json!(true))
        .await;
    t.colour("the open list is in the picture", &feed, UNDER_LIST, LIST)
        .await;
    t.close_all().await?;
    let _ = end.send(());
    let ended = tokio::time::timeout(Duration::from_secs(20), task).await;
    t.check("the client ends", matches!(ended, Ok(Ok(()))), &ended);
    let asked = unasked();
    // Chromium opens one connection to its search page ahead at each start and
    // sends no request on it; the switch for it would also stop the pages' own.
    let only = asked.iter().all(|host| host == "www.google.com");
    t.check("the browser itself asks nobody else", only, asked);
    failed.append(&mut t.failed);

    println!("{} checks failed", failed.len());
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join("; "))
    }
}
