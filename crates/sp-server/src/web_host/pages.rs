//! Which web pages are loaded in the page host, and what each one is doing
//! (#415; pure: the time comes in, what is to be done goes out).
//!
//! - At most [`MAX_LOADED`] pages are loaded. For one more, the page unused
//!   longest is closed: never the live one, the one being clicked, or one
//!   marked `keep_loaded`; the one loaded ahead only when nothing else can go.
//!   With nothing to close the new page is refused ([`Full`]).
//! - An address is checked by the server ([`Do::Check`]) before the host gets
//!   it, at every open.
//! - A page whose process ended or that did not load is loaded again after a
//!   growing wait. When the host itself ended, every loaded page is opened
//!   again in the next one.
//! - A page is live per presentation: one can play off program while another
//!   is on it.
//! - One page at a time is in the operator's hand, the one opened last;
//!   only it takes input.
//! - The program gets a page's pictures only from when it is there
//!   ([`Feed::open`]), so a load is never seen on the wall.
//! - An opening has a number ([`Page::run`]): what the host still says about
//!   an older opening is dropped.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use sp_core::web_page::{WebPage, WebPageError};
use sp_web::protocol::{Command, Input, InputError, Page, View};

use super::feed::Feed;

pub const MAX_LOADED: usize = 3;
/// A page counts as being clicked this long after the last input.
pub const CLICKED_MS: i64 = 60_000;
/// A page that is not there after this counts as failed (and may still come).
pub const LOAD_LIMIT_MS: i64 = 60_000;
/// A page still loading after this is shown as far as it is: some pages never
/// stop loading.
pub const SHOW_LOADING_MS: i64 = 5_000;
/// The waits before a crashed page is loaded again; the last one repeats.
/// A page that did not load starts at the second one.
const RELOAD_WAITS_MS: [i64; 5] = [500, 2_000, 10_000, 30_000, 60_000];
/// A page that ran this long starts with the shortest wait again.
const STEADY_MS: i64 = 60_000;

/// Why a page is not shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Its address is not allowed, or is not found.
    Address(WebPageError),
    /// This PC's own addresses could not be read, so nothing is let through.
    Unchecked,
    /// The browser's error code.
    Network(i32),
    TimedOut,
    /// The browser opened no page.
    NotOpened,
}

impl Failure {
    /// The dashboard's text.
    pub fn text(self) -> String {
        match self {
            Self::Address(why) => why.text().to_string(),
            Self::Unchecked => "Adresu sa nepodarilo overiť.".to_string(),
            // net_error_list.h: name not resolved, no internet, no answer,
            // refused, a wrong certificate.
            Self::Network(-105) => WebPageError::NotFound.text().to_string(),
            Self::Network(-106) => "Počítač nie je pripojený na internet.".to_string(),
            Self::Network(-7 | -118) => "Server neodpovedá.".to_string(),
            Self::Network(-102) => "Server odmietol spojenie.".to_string(),
            Self::Network(-299..=-200) => {
                "Stránka má neplatný bezpečnostný certifikát.".to_string()
            }
            Self::Network(code) => format!("Stránku sa nepodarilo načítať (chyba {code})."),
            Self::TimedOut => "Stránka sa nenačítala do minúty.".to_string(),
            Self::NotOpened => "Prehliadač stránku neotvoril.".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Loading,
    /// The server's answer (200, 404) belongs to it.
    Ready {
        http_status: i32,
    },
    Failed(Failure),
    /// Its process, or the whole host, ended; it is loaded again by itself.
    Crashed,
}

impl State {
    /// The API's name of it. A page that is not in the list is `not_loaded`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::Ready { .. } => "ready",
            Self::Failed(_) => "failed",
            Self::Crashed => "crashed",
        }
    }
}

/// Who wants a page loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// It plays in this presentation (`playlists.id`).
    Live(i64),
    /// Somebody works with it in the dashboard.
    Clicked,
    /// It comes after the live one.
    Ahead,
}

/// Every loaded page must stay, so no other can be loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

impl Full {
    pub fn text(self) -> &'static str {
        "Naraz môžu byť načítané najviac 3 stránky a žiadnu z nich nemožno zavrieť."
    }
}

/// Why an input did not go to the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    NotLoaded,
    /// Another page is in the hand.
    NotOpen,
    /// It shows nothing that could take it.
    NotReady,
    Input(InputError),
}

/// What the client has to do, in this order.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Check the address, then call [`Pages::checked`].
    Check {
        page: Page,
        url: String,
    },
    Send(Command),
}

struct Entry {
    run: u64,
    page: WebPage,
    state: State,
    since_ms: i64,
    /// The host has it open.
    opened: bool,
    used_ms: i64,
    /// Crashes in a row.
    crashes: u32,
    /// When a crashed or failed page is loaded again.
    reload_ms: Option<i64>,
    /// Loads in a row that failed.
    fails: u32,
    feed: Arc<Feed>,
}

impl Entry {
    fn set(&mut self, state: State, now_ms: i64) {
        self.state = state;
        self.since_ms = now_ms;
        self.reload_ms = None;
    }

    /// It did not load: the program keeps the picture it has, and it is tried
    /// again.
    fn fail(&mut self, why: Failure, now_ms: i64) {
        self.set(State::Failed(why), now_ms);
        self.feed.hold();
        self.fails += 1;
        // One that is only slow may still come: the longest wait.
        let step = if why == Failure::TimedOut {
            RELOAD_WAITS_MS.len()
        } else {
            self.fails as usize
        };
        self.reload_ms = Some(now_ms + reload_wait(step));
    }
}

/// The wait before try `step` (from 0).
fn reload_wait(step: usize) -> i64 {
    RELOAD_WAITS_MS[step.min(RELOAD_WAITS_MS.len() - 1)]
}

fn view(page: &WebPage) -> View {
    View {
        width: page.width,
        height: page.height,
        zoom_percent: page.zoom_percent,
    }
}

/// One loaded page, for the API.
#[derive(Clone)]
pub struct PageStatus {
    pub id: i64,
    pub state: State,
    pub live: bool,
    pub clicked: bool,
    pub keep_loaded: bool,
    pub crashes: u32,
    /// The page's size, the space of its inputs.
    pub size: (u32, u32),
    pub feed: Arc<Feed>,
}

#[derive(Default)]
pub struct Pages {
    entries: BTreeMap<i64, Entry>,
    /// Presentation → its page that plays.
    live: BTreeMap<i64, i64>,
    /// The page in the hand, and until when it counts as being clicked.
    clicked: Option<(i64, i64)>,
    ahead: Option<i64>,
    /// The host runs and takes commands.
    up: bool,
    runs: u64,
    todo: VecDeque<Do>,
}

impl Pages {
    /// Load `page`, or use it on when it is loaded. A failed page is tried
    /// again, unless it is only loaded ahead.
    pub fn load(&mut self, id: i64, page: &WebPage, why: Why, now_ms: i64) -> Result<(), Full> {
        let (live, clicked, ahead) = (self.live.clone(), self.clicked, self.ahead);
        match why {
            Why::Live(presentation) => {
                self.leave_program(presentation, now_ms);
                self.live.insert(presentation, id);
            }
            Why::Clicked => self.clicked = Some((id, now_ms + CLICKED_MS)),
            Why::Ahead => self.ahead = Some(id),
        }
        if self.entries.contains_key(&id) {
            self.edit(id, page, now_ms);
            if let Some(e) = self.entries.get_mut(&id) {
                e.used_ms = now_ms;
                if matches!(e.state, State::Failed(_)) && why != Why::Ahead {
                    self.begin(id, now_ms);
                }
            }
            return Ok(());
        }
        if let Err(full) = self.make_room(now_ms) {
            (self.live, self.clicked, self.ahead) = (live, clicked, ahead);
            return Err(full);
        }
        self.runs += 1;
        let entry = Entry {
            run: self.runs,
            page: page.clone(),
            state: State::Loading,
            since_ms: now_ms,
            opened: false,
            used_ms: now_ms,
            crashes: 0,
            fails: 0,
            reload_ms: None,
            feed: Arc::default(),
        };
        entry.feed.set_gain(page.gain_db);
        self.entries.insert(id, entry);
        self.begin(id, now_ms);
        Ok(())
    }

    /// No page plays in this presentation any more; the one that did stays
    /// loaded.
    pub fn leave_program(&mut self, presentation: i64, now_ms: i64) {
        let was = self.live.remove(&presentation);
        if let Some(e) = was.and_then(|id| self.entries.get_mut(&id)) {
            e.used_ms = now_ms;
        }
    }

    fn is_live(&self, id: i64) -> bool {
        self.live.values().any(|live| *live == id)
    }

    /// The operator still looks at page `id`; `false` when it is not in the
    /// hand any more.
    pub fn still_open(&mut self, id: i64, now_ms: i64) -> bool {
        match &mut self.clicked {
            Some((open, until)) if *open == id => {
                *until = now_ms + CLICKED_MS;
                true
            }
            _ => false,
        }
    }

    fn is_clicked(&self, id: i64, now_ms: i64) -> bool {
        self.clicked
            .is_some_and(|(clicked, until)| clicked == id && now_ms < until)
    }

    fn make_room(&mut self, now_ms: i64) -> Result<(), Full> {
        while self.entries.len() >= MAX_LOADED {
            let may_go = |(id, e): &(&i64, &Entry)| {
                !self.is_live(**id) && !self.is_clicked(**id, now_ms) && !e.page.keep_loaded
            };
            let (id, _) = self
                .entries
                .iter()
                .filter(may_go)
                .min_by_key(|(id, e)| (self.ahead == Some(**id), e.used_ms))
                .ok_or(Full)?;
            let id = *id;
            self.close(id);
        }
        Ok(())
    }

    /// Close a page; it is `not_loaded` then.
    pub fn close(&mut self, id: i64) {
        let Some(e) = self.entries.remove(&id) else {
            return;
        };
        self.live.retain(|_, live| *live != id);
        self.clicked.take_if(|(clicked, _)| *clicked == id);
        self.ahead.take_if(|ahead| *ahead == id);
        if e.opened {
            let page = Page { id, run: e.run };
            self.todo.push_back(Do::Send(Command::Close { page }));
        }
    }

    /// Load the page's address from the start. Without a host it waits for
    /// [`Self::host_started`].
    fn begin(&mut self, id: i64, now_ms: i64) {
        if let Some(e) = self.entries.get_mut(&id) {
            e.set(State::Loading, now_ms);
            e.feed.hold();
            if self.up {
                self.todo.push_back(Do::Check {
                    page: Page { id, run: e.run },
                    url: e.page.url.clone(),
                });
            }
        }
    }

    /// The address of [`Do::Check`] was judged.
    pub fn checked(&mut self, page: Page, url: &str, result: Result<String, Failure>, now_ms: i64) {
        let next_run = self.runs + 1;
        let Some(e) = self.current(page) else {
            return;
        };
        if e.page.url != url {
            return; // edited meanwhile; the new address has its own check
        }
        let command = match result {
            Ok(url) if e.opened => Command::Navigate { page, url },
            Ok(url) => {
                e.opened = true;
                let view = view(&e.page);
                Command::Open { page, url, view }
            }
            Err(why) => {
                e.fail(why, now_ms);
                if !std::mem::take(&mut e.opened) {
                    return;
                }
                // The page of the old address must not stand for the new one,
                // and what it still says is of another opening.
                e.run = next_run;
                e.feed.end();
                self.runs = next_run;
                Command::Close { page }
            }
        };
        self.todo.push_back(Do::Send(command));
    }

    /// New settings of a page; nothing happens when it is not loaded.
    pub fn edit(&mut self, id: i64, page: &WebPage, now_ms: i64) {
        let Some(e) = self.entries.get_mut(&id) else {
            return;
        };
        let old = std::mem::replace(&mut e.page, page.clone());
        e.feed.set_gain(page.gain_db);
        if e.opened && view(&old) != view(page) {
            self.todo.push_back(Do::Send(Command::SetView {
                page: Page { id, run: e.run },
                view: view(page),
            }));
        }
        if old.url != page.url {
            self.begin(id, now_ms);
        }
    }

    /// What the store holds now: edits are applied, removed pages closed.
    pub fn stored(&mut self, all: &BTreeMap<i64, WebPage>, now_ms: i64) {
        let ids: Vec<i64> = self.entries.keys().copied().collect();
        for id in ids {
            match all.get(&id) {
                Some(page) => self.edit(id, page, now_ms),
                None => self.close(id),
            }
        }
    }

    /// Give an input to the page in the hand.
    pub fn input(&mut self, id: i64, input: Input, now_ms: i64) -> Result<(), Refused> {
        let e = self.entries.get_mut(&id).ok_or(Refused::NotLoaded)?;
        input
            .check(e.page.width, e.page.height)
            .map_err(Refused::Input)?;
        if self.clicked.is_none_or(|(open, _)| open != id) {
            return Err(Refused::NotOpen);
        }
        self.clicked = Some((id, now_ms + CLICKED_MS));
        e.used_ms = now_ms;
        let there = matches!(e.state, State::Loading | State::Ready { .. });
        if input == Input::Reload && !(there && e.opened) {
            self.begin(id, now_ms);
            return Ok(());
        }
        if !e.opened || (!there && input != Input::Back) {
            return Err(Refused::NotReady);
        }
        let page = Page { id, run: e.run };
        self.todo
            .push_back(Do::Send(Command::Input { page, input }));
        Ok(())
    }

    /// A host runs: open every page in it.
    pub fn host_started(&mut self, now_ms: i64) {
        self.up = true;
        self.todo.clear();
        let ids: Vec<i64> = self.entries.keys().copied().collect();
        for id in ids {
            self.runs += 1;
            if let Some(e) = self.entries.get_mut(&id) {
                e.run = self.runs;
                e.opened = false;
            }
            self.begin(id, now_ms);
        }
    }

    /// The host ended, or could not be started.
    pub fn host_ended(&mut self, now_ms: i64) {
        self.up = false;
        self.todo.clear();
        for e in self.entries.values_mut() {
            // One that never got into a host still waits for its first.
            if std::mem::take(&mut e.opened) {
                e.set(State::Crashed, now_ms);
            }
            e.feed.end();
        }
    }

    /// The entry of this very opening.
    fn current(&mut self, page: Page) -> Option<&mut Entry> {
        self.entries.get_mut(&page.id).filter(|e| e.run == page.run)
    }

    /// Where the pictures and the sound of this opening go.
    pub fn feed_of(&mut self, page: Page) -> Option<Arc<Feed>> {
        self.current(page).map(|e| e.feed.clone())
    }

    /// Where the pictures and the sound of a loaded page come from.
    pub fn feed(&self, id: i64) -> Option<Arc<Feed>> {
        self.entries.get(&id).map(|e| e.feed.clone())
    }

    pub fn loading(&mut self, page: Page, now_ms: i64) {
        if let Some(e) = self.current(page) {
            e.set(State::Loading, now_ms);
        }
    }

    pub fn loaded(&mut self, page: Page, http_status: i32, now_ms: i64) {
        if let Some(e) = self.current(page) {
            e.set(State::Ready { http_status }, now_ms);
            e.fails = 0;
            e.feed.open();
        }
    }

    /// The first reason stays: what follows a refused address is its effect.
    pub fn failed(&mut self, page: Page, why: Failure, now_ms: i64) {
        if let Some(e) = self.current(page)
            && !matches!(e.state, State::Failed(_))
        {
            e.fail(why, now_ms);
        }
    }

    /// CEF opened nothing for this page.
    pub fn not_opened(&mut self, page: Page, now_ms: i64) {
        if let Some(e) = self.current(page) {
            e.opened = false;
            e.fail(Failure::NotOpened, now_ms);
        }
    }

    /// The page's process ended (`gone`: the page closed itself, so the
    /// host has it no more).
    pub fn crashed(&mut self, page: Page, gone: bool, now_ms: i64) {
        let Some(e) = self.current(page) else {
            return;
        };
        let ran = matches!(e.state, State::Ready { .. }) && now_ms - e.since_ms >= STEADY_MS;
        e.crashes = if ran { 1 } else { e.crashes + 1 };
        e.opened &= !gone;
        e.set(State::Crashed, now_ms);
        e.feed.hold();
        e.reload_ms = Some(now_ms + reload_wait(e.crashes as usize - 1));
    }

    /// What only the time brings.
    pub fn tick(&mut self, now_ms: i64) {
        if !self.up {
            return;
        }
        let mut again = Vec::new();
        for (id, e) in &mut self.entries {
            let loading_ms = now_ms - e.since_ms;
            if e.state == State::Loading && loading_ms >= LOAD_LIMIT_MS {
                e.fail(Failure::TimedOut, now_ms);
            } else if e.state == State::Loading && e.opened && loading_ms >= SHOW_LOADING_MS {
                e.feed.open();
            }
            if e.reload_ms.is_some_and(|at| now_ms >= at) {
                again.push(*id);
            }
        }
        for id in again {
            self.begin(id, now_ms);
        }
    }

    /// What is to be done now, once.
    pub fn take_todo(&mut self) -> VecDeque<Do> {
        std::mem::take(&mut self.todo)
    }

    /// A host is needed only while a page is loaded.
    pub fn wants_host(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn status(&self, now_ms: i64) -> Vec<PageStatus> {
        self.entries
            .iter()
            .map(|(id, e)| PageStatus {
                id: *id,
                state: e.state,
                live: self.is_live(*id),
                clicked: self.is_clicked(*id, now_ms),
                keep_loaded: e.page.keep_loaded,
                crashes: e.crashes,
                size: (e.page.width, e.page.height),
                feed: e.feed.clone(),
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "pages_tests.rs"]
mod tests;
