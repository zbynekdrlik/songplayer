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
//!   only it takes input. A person's click takes the hand; a view that only
//!   follows the program or joins again gets it when it is free.
//! - The hand is free once the last view of its page was closed
//!   ([`REJOIN_MS`] later when its line broke). Opened without a view (the
//!   API's `open`) a page is in it for [`CLICKED_MS`].
//! - The program gets a page's pictures only from when it is there
//!   ([`Feed::open`]), so a load is never seen on the wall. From then on only
//!   a failure takes them away, never slowness: a page may load for ever.
//! - An opening has a number ([`Page::run`]): what the host still says about
//!   an older opening is dropped.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use sp_core::web_page::{WebPage, WebPageError};
use sp_web::protocol::{Command, Input, InputError, Page, View};

use super::feed::Feed;
use super::files::Folder;

#[path = "pages_hand.rs"]
mod hand;
pub use hand::Marked;
#[path = "pages_asks.rs"]
mod asks;
pub use asks::Asked;
#[path = "pages_files.rs"]
mod files;
pub use files::NoSlot;

pub const MAX_LOADED: usize = 3;
/// A page nobody has a view of counts as being clicked this long after it was
/// opened and after each input.
pub const CLICKED_MS: i64 = 60_000;
/// A view whose line broke joins again within this time (2 s and the way).
pub const REJOIN_MS: i64 = 5_000;
/// A page of which nothing came in this time counts as failed (and may still
/// come).
pub const LOAD_LIMIT_MS: i64 = 60_000;
/// What a page that waits for the first download of the browser says.
pub const GETTING_SK: &str = "Sťahuje sa prehliadač, prvýkrát to trvá asi minútu…";
/// A page whose document stands this long is shown as far as it is: some
/// pages never stop loading.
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
    /// Nothing to show came: a file to save, or an empty answer.
    NotAPage,
    /// The browser opened no page.
    NotOpened,
    /// The browser itself does not run.
    Browser,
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
            Self::NotAPage => "Adresa nie je stránka.".to_string(),
            Self::NotOpened => "Prehliadač stránku neotvoril.".to_string(),
            Self::Browser => "Prehliadač stránok nebeží.".to_string(),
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

/// Why a page did not come into the hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoHand {
    Full,
    /// Somebody works with another page.
    Taken,
}

impl NoHand {
    pub fn text(self) -> &'static str {
        match self {
            Self::Full => Full.text(),
            Self::Taken => "Otvorená je iná stránka.",
        }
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
    /// Since when a document of its address stands.
    stands_ms: Option<i64>,
    /// When its settings were given last, in [`Pages::changes`].
    changed: u64,
    used_ms: i64,
    /// Crashes in a row.
    crashes: u32,
    /// When a crashed or failed page is loaded again.
    reload_ms: Option<i64>,
    /// Loads in a row that failed.
    fails: u32,
    /// Where the mouse is while its button is held.
    held: Option<(i32, i32)>,
    marked: Marked,
    feed: Arc<Feed>,
    /// Its questions that wait for an answer.
    asks: VecDeque<asks::Ask>,
    /// What it was given, until it is closed.
    files: Vec<Arc<Folder>>,
}

impl Entry {
    fn set(&mut self, state: State, now_ms: i64) {
        self.state = state;
        self.since_ms = now_ms;
        self.reload_ms = None;
    }

    /// The program keeps the picture it has until the page is there again.
    fn hold(&mut self) {
        self.stands_ms = None;
        self.feed.hold();
    }

    /// It did not load: the program keeps the picture it has, and it is tried
    /// again.
    fn fail(&mut self, why: Failure, now_ms: i64) {
        self.set(State::Failed(why), now_ms);
        self.hold();
        self.fails += 1;
        // One that is only slow may still come, a file stays one: the longest
        // wait.
        let step = if matches!(why, Failure::TimedOut | Failure::NotAPage) {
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
    /// Why it is not shown.
    pub reason: Option<String>,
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
    /// The page opened last, and until when it is in the hand with no view of
    /// it open.
    clicked: Option<(i64, i64)>,
    /// How many views of a page are open.
    views: BTreeMap<i64, u32>,
    ahead: Option<i64>,
    /// The host runs and takes commands.
    up: bool,
    /// The browser itself is being got (~70 s, once a version).
    getting: bool,
    /// Why the last host is no more, until the next one runs.
    down: Option<String>,
    runs: u64,
    /// Counts the questions of all pages.
    questions: u64,
    /// Counts the loads: a read of the store that began before one knows less
    /// than it.
    changes: u64,
    todo: VecDeque<Do>,
}

impl Pages {
    /// Load `page`, or use it on when it is loaded. A failed page is tried
    /// again, unless it is only loaded ahead.
    pub fn load(&mut self, id: i64, page: &WebPage, why: Why, now_ms: i64) -> Result<(), Full> {
        let (live, clicked, ahead) = (self.live.clone(), self.clicked, self.ahead);
        self.changes += 1;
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
                e.changed = self.changes;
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
            stands_ms: None,
            changed: self.changes,
            used_ms: now_ms,
            crashes: 0,
            fails: 0,
            held: None,
            marked: Marked::default(),
            asks: VecDeque::new(),
            files: Vec::new(),
            reload_ms: None,
            feed: Arc::default(),
        };
        entry.feed.set_gain(page.gain_db);
        self.entries.insert(id, entry);
        self.begin(id, now_ms);
        Ok(())
    }

    /// Load `page` into the operator's hand for a view that opens; its end is
    /// [`Self::view_closed`]. Without a person's click (`clicked`) only when no
    /// other page is in the hand.
    pub fn take(
        &mut self,
        id: i64,
        page: &WebPage,
        clicked: bool,
        now_ms: i64,
    ) -> Result<(), NoHand> {
        if !clicked && !self.may_take(id, now_ms) {
            return Err(NoHand::Taken);
        }
        let until = self.clicked.filter(|(open, _)| *open == id);
        let until = until.map_or(now_ms, |(_, until)| until);
        self.load(id, page, Why::Clicked, now_ms)
            .map_err(|Full| NoHand::Full)?;
        // The view holds it, no time does.
        self.clicked = Some((id, until));
        *self.views.entry(id).or_default() += 1;
        if self.views[&id] == 1 {
            self.watch(id, true);
        }
        Ok(())
    }

    /// Whether no other page than `id` is in the hand.
    pub fn may_take(&self, id: i64, now_ms: i64) -> bool {
        self.in_hand(now_ms).is_none_or(|open| open == id)
    }

    /// A view of page `id` that had the hand is no more; `broken`: its line
    /// broke, so it may join again.
    pub fn view_closed(&mut self, id: i64, broken: bool, now_ms: i64) {
        let left = self.views.get(&id).map_or(0, |open| open.saturating_sub(1));
        if left > 0 {
            self.views.insert(id, left);
            return;
        }
        self.views.remove(&id);
        self.watch(id, false);
        if let Some(e) = self.entries.get_mut(&id) {
            e.used_ms = now_ms;
        }
        if let Some((open, until)) = &mut self.clicked
            && broken
            && *open == id
        {
            *until = (*until).max(now_ms + REJOIN_MS);
        }
    }

    fn in_hand(&self, now_ms: i64) -> Option<i64> {
        let (open, until) = self.clicked?;
        (now_ms < until || self.views.contains_key(&open)).then_some(open)
    }

    /// No page plays in this presentation any more; the one that did stays
    /// loaded.
    pub fn leave_program(&mut self, presentation: i64, now_ms: i64) {
        let was = self.live.remove(&presentation);
        if let Some(e) = was.and_then(|id| self.entries.get_mut(&id)) {
            e.used_ms = now_ms;
        }
    }

    pub fn plays(&self, presentation: i64) -> bool {
        self.live.contains_key(&presentation)
    }

    fn is_live(&self, id: i64) -> bool {
        self.live.values().any(|live| *live == id)
    }

    /// Whether no other page was opened since page `id`.
    pub fn still_open(&self, id: i64) -> bool {
        self.clicked.is_some_and(|(open, _)| open == id)
    }

    fn is_clicked(&self, id: i64, now_ms: i64) -> bool {
        self.in_hand(now_ms) == Some(id)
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
        self.cancel_asks(id);
        if let Some(e) = self.entries.get_mut(&id) {
            e.set(State::Loading, now_ms);
            e.hold();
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
        let watched = self.views.contains_key(&page.id);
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
                e.held = None;
                Command::Open {
                    page,
                    url,
                    view: view(&e.page),
                    css: e.page.css.clone(),
                }
            }
            Err(why) => {
                e.fail(why, now_ms);
                if !std::mem::take(&mut e.opened) {
                    return;
                }
                // The page of the old address must not stand for the new one,
                // and what it still says is of another opening.
                e.run = next_run;
                e.asks.clear();
                e.feed.end();
                self.runs = next_run;
                Command::Close { page }
            }
        };
        let opens = matches!(command, Command::Open { .. });
        self.todo.push_back(Do::Send(command));
        if opens && watched {
            self.watch(page.id, true);
        }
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
        if e.opened && old.css != page.css {
            self.todo.push_back(Do::Send(Command::SetCss {
                page: Page { id, run: e.run },
                css: page.css.clone(),
            }));
        }
        if old.url != page.url {
            self.begin(id, now_ms);
        }
    }

    /// A read of the store begins; its answer comes to [`Self::stored`] with
    /// this number.
    pub fn read_begins(&self) -> u64 {
        self.changes
    }

    /// What the store held at read `began`: edits are applied, removed pages
    /// closed. A page loaded since then is left: the read may not know it.
    pub fn stored(&mut self, all: &BTreeMap<i64, WebPage>, began: u64, now_ms: i64) {
        let known = self.entries.iter().filter(|(_, e)| e.changed <= began);
        let ids: Vec<i64> = known.map(|(id, _)| *id).collect();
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
        if !self.views.contains_key(&id) {
            self.clicked = Some((id, now_ms + CLICKED_MS));
        }
        e.used_ms = now_ms;
        let there = matches!(e.state, State::Loading | State::Ready { .. });
        if input == Input::Reload && !(there && e.opened) {
            self.begin(id, now_ms);
            return Ok(());
        }
        let always = matches!(input, Input::Back | Input::Release { .. });
        if !e.opened || !(there || always) {
            return Err(Refused::NotReady);
        }
        if !e.holds(&input) {
            return Ok(());
        }
        let page = Page { id, run: e.run };
        // The page waits for an answer and would not go.
        if matches!(input, Input::Back | Input::Reload) {
            self.cancel_asks(id);
        }
        self.todo
            .push_back(Do::Send(Command::Input { page, input }));
        Ok(())
    }

    /// A host runs: open every page in it.
    pub fn host_started(&mut self, now_ms: i64) {
        self.up = true;
        self.down = None;
        self.todo.clear();
        let ids: Vec<i64> = self.entries.keys().copied().collect();
        for id in ids {
            self.runs += 1;
            if let Some(e) = self.entries.get_mut(&id) {
                e.run = self.runs;
                e.opened = false;
                e.asks.clear();
                e.mark("", false);
            }
            self.begin(id, now_ms);
        }
    }

    pub fn getting(&mut self, getting: bool) {
        self.getting = getting;
    }

    /// The host ended, or could not be started; `why`, unless it was meant.
    pub fn host_ended(&mut self, why: Option<String>, now_ms: i64) {
        self.up = false;
        self.down = why;
        self.todo.clear();
        for e in self.entries.values_mut() {
            e.files.clear();
            // One that never got into a host still waits for its first.
            if std::mem::take(&mut e.opened) {
                e.set(State::Crashed, now_ms);
            }
            e.stands_ms = None;
            e.asks.clear();
            e.feed.end();
        }
    }

    /// The host was ended to sign out of every page: nothing crashed.
    pub fn signed_out(&mut self, now_ms: i64) {
        for e in self.entries.values_mut() {
            if e.state == State::Crashed {
                e.set(State::Loading, now_ms);
            }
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

    /// A document of the page took its place.
    pub fn committed(&mut self, page: Page, now_ms: i64) {
        if self.current(page).is_some() {
            self.cancel_asks(page.id);
        }
        if let Some(e) = self.current(page) {
            if e.state != State::Loading {
                e.set(State::Loading, now_ms);
            }
            e.stands_ms = Some(now_ms);
            e.mark("", false);
            e.feed.committed();
        }
    }

    /// The page that stands is whole. After a new address it can still be the
    /// one before: the new one was a file to save, or an empty answer.
    pub fn loaded(&mut self, page: Page, http_status: i32, now_ms: i64) {
        self.given_up(page, now_ms);
        if let Some(e) = self.current(page)
            && (e.feed.is_open() || e.stands_ms.is_some())
        {
            e.set(State::Ready { http_status }, now_ms);
            e.fails = 0;
            e.feed.open();
        }
    }

    /// The browser gave the navigation up. When the page has no document of
    /// its address, its address is none of a page.
    pub fn given_up(&mut self, page: Page, now_ms: i64) {
        if let Some(e) = self.current(page)
            && e.state == State::Loading
            && !e.feed.is_open()
            && e.stands_ms.is_none()
        {
            e.fail(Failure::NotAPage, now_ms);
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
        e.asks.clear();
        if gone {
            e.files.clear();
        }
        e.set(State::Crashed, now_ms);
        e.hold();
        e.reload_ms = Some(now_ms + reload_wait(e.crashes as usize - 1));
    }

    /// What only the time brings.
    pub fn tick(&mut self, now_ms: i64) {
        if !self.up {
            return;
        }
        self.let_go_left(now_ms);
        let mut again = Vec::new();
        for (id, e) in &mut self.entries {
            if e.state == State::Loading && !e.feed.is_open() {
                match e.stands_ms {
                    Some(since) if now_ms - since >= SHOW_LOADING_MS => e.feed.open(),
                    None if now_ms - e.since_ms >= LOAD_LIMIT_MS => {
                        e.fail(Failure::TimedOut, now_ms);
                    }
                    _ => {}
                }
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

    /// What is said of a page, and why it is not shown.
    fn told(&self, state: State) -> (State, Option<String>) {
        match (state, &self.down) {
            (State::Loading | State::Crashed, Some(why)) => {
                let browser = Failure::Browser;
                let text = format!("{} ({why})", browser.text());
                (State::Failed(browser), Some(text))
            }
            (State::Loading, None) if self.getting => (state, Some(GETTING_SK.to_string())),
            (State::Failed(why), _) => (state, Some(why.text())),
            _ => (state, None),
        }
    }

    pub fn status(&self, now_ms: i64) -> Vec<PageStatus> {
        let status = |(id, e): (&i64, &Entry)| {
            let (state, reason) = self.told(e.state);
            PageStatus {
                id: *id,
                state,
                reason,
                live: self.is_live(*id),
                clicked: self.is_clicked(*id, now_ms),
                keep_loaded: e.page.keep_loaded,
                crashes: e.crashes,
                size: (e.page.width, e.page.height),
                feed: e.feed.clone(),
            }
        };
        self.entries.iter().map(status).collect()
    }
}

#[cfg(test)]
#[path = "pages_tests.rs"]
mod tests;
