//! SongPlayer's side of the page host (#415): starts the host while a page
//! is loaded, tells it what [`Pages`] decided, takes what it reports, and
//! starts it again when it ended or hangs.
//!
//! - One task ([`run`]) owns the host. Everybody else changes [`Pages`]
//!   through [`WebHost`] and wakes the task.
//! - The address of every open is judged by `presentation::web_address`;
//!   everything a page opens itself goes through [`Proxy`], which judges each
//!   connection.
//! - The settings come from the store, read each [`STORED_EVERY`] while a page
//!   is loaded: an edit is applied and a removed page closed, whoever made it.
//! - CEF's files are got as soon as an item is a page ([`prepared`]): on the
//!   first load the program would wait for 352 MB. That is a background job
//!   and waits while those are held; a page that is loaded waits for nothing.
//! - Nothing waits for a hanging host: no word for [`SILENCE`]
//!   ([`FIRST_PAGE_WAIT`] before its first page came), or a write it does not
//!   take in that time, ends it. The next one starts after the wait of the
//!   ASIO host (`audio_host::restart`: 2, 10, 30, 60 s).
//! - An address is never logged: it can hold a room's password.

use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use futures::future::BoxFuture;
use futures::stream::{self, FuturesUnordered, StreamExt};
use sp_core::web_page::WebPage;
use sp_web::ask::Answer;
#[cfg(test)]
use sp_web::ask::Question;
use sp_web::bundle::NoBundle;
use sp_web::protocol::{
    Command, Event, FromHost, Input, PROTOCOL, Page, WireError, read_from_host, write,
};
use sp_web::reach::Reach;
use sqlx::SqlitePool;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, broadcast};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, sleep_until, timeout};
use tracing::{info, warn};

use super::feed::{Feed, SharedTexture, TextureSet};
use super::files::{self, Slot};
use super::launch::{Setup, Tries};
use super::pages::{
    Asked, Do, Failure, Full, Marked, NoHand, NoSlot, PageStatus, Pages, Refused, Why,
};
use super::proxy::{Guests, Proxy};
use super::sign_out::Waiting;
use super::stored;
use super::view::Eyes;
use crate::audio_host::restart::after_host_end;
use crate::background_hold::{self, Job};
use crate::presentation::web_address::{AddressError, Network, check, local_program};
use crate::video_upgrade::disk::free_bytes;

/// A host that says nothing for this long hangs.
pub const SILENCE: Duration = Duration::from_secs(3);
/// From the start of its process to the running browser.
pub const HELLO_WAIT: Duration = Duration::from_secs(60);
/// The same for a running browser whose first page did not come yet: a new
/// profile kept one silent for over 3 s on a busy PC, nothing of it is on the
/// program, and a new start only takes longer.
pub const FIRST_PAGE_WAIT: Duration = Duration::from_secs(15);
/// How long a host may take to close its pages (it gives them 3 s), write the
/// logins and end.
const QUIT_WAIT: Duration = Duration::from_secs(6);
const TICK: Duration = Duration::from_millis(250);
pub const STORED_EVERY: Duration = Duration::from_secs(1);
/// How often is looked for the first item that is a page.
const PAGE_ITEMS_EVERY: Duration = Duration::from_secs(10);

/// What the host is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostState {
    /// No page is loaded.
    Off,
    /// Its files are got ready and its process starts.
    Starting,
    Running {
        cef: String,
    },
    /// It ended or did not start; it is started again after a wait.
    Waiting {
        reason: String,
    },
}

/// For the API.
#[derive(Clone)]
pub struct Status {
    pub host: HostState,
    /// Hosts that ran since SongPlayer started.
    pub starts: u64,
    pub pages: Vec<PageStatus>,
}

struct Inner {
    pages: Pages,
    host: HostState,
    starts: u64,
}

/// The loaded pages, shared by the API, the player and the client's task.
pub struct WebHost {
    inner: Mutex<Inner>,
    wake: Notify,
    origin: Instant,
    /// The thread of the operator's views ([`WebHost::eyes`]).
    eyes: Mutex<Weak<Eyes>>,
    /// Where the files for the pages are; the host may read them there.
    files: OnceLock<PathBuf>,
    signing_out: Mutex<Waiting>,
}

impl Default for WebHost {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                pages: Pages::default(),
                host: HostState::Off,
                starts: 0,
            }),
            wake: Notify::new(),
            origin: Instant::now(),
            eyes: Mutex::default(),
            files: OnceLock::new(),
            signing_out: Mutex::default(),
        }
    }
}

impl WebHost {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn views(&self) -> MutexGuard<'_, Weak<Eyes>> {
        self.eyes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn signing_out(&self) -> MutexGuard<'_, Waiting> {
        self.signing_out
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Let the task look what there is to do.
    pub(super) fn wake(&self) {
        self.wake.notify_one();
    }

    /// Whether a page plays in this presentation.
    pub fn plays(&self, presentation: i64) -> bool {
        self.lock().pages.plays(presentation)
    }

    fn now_ms(&self) -> i64 {
        self.origin.elapsed().as_millis() as i64
    }

    /// Change the pages and let the task do what follows.
    fn pages<T>(&self, change: impl FnOnce(&mut Pages, i64) -> T) -> T {
        let now = self.now_ms();
        let result = change(&mut self.lock().pages, now);
        self.wake.notify_one();
        result
    }

    /// Load a page; its pictures and sound come through the [`Feed`].
    pub fn load(&self, id: i64, page: &WebPage, why: Why) -> Result<Arc<Feed>, Full> {
        self.pages(|p, now| {
            p.load(id, page, why, now)?;
            p.feed(id).ok_or(Full)
        })
    }

    /// Load a page into the operator's hand for a view ([`Pages::take`]).
    pub fn take(
        self: &Arc<Self>,
        id: i64,
        page: &WebPage,
        clicked: bool,
    ) -> Result<InHand, NoHand> {
        self.pages(|p, now| p.take(id, page, clicked, now))?;
        Ok(InHand {
            host: self.clone(),
            page: id,
            broken: true,
            pressed: false,
        })
    }

    /// This presentation plays no page any more.
    pub fn leave_program(&self, presentation: i64) {
        self.pages(|p, now| p.leave_program(presentation, now));
    }

    /// Whether a view of page `id` could have the hand now without a click.
    pub fn may_take(&self, id: i64) -> bool {
        let now = self.now_ms();
        self.lock().pages.may_take(id, now)
    }

    /// `false`: another page was opened since page `id`.
    pub fn still_open(&self, id: i64) -> bool {
        self.lock().pages.still_open(id)
    }

    /// As when its item is removed.
    #[cfg(test)]
    pub(crate) fn close_for_test(&self, id: i64) {
        self.pages(|p, _| p.close(id));
    }

    /// What a host says of page `id`, whose opening is the first one.
    #[cfg(test)]
    pub(crate) fn mark_for_test(&self, id: i64, text: &str) {
        let page = Page { id, run: 1 };
        self.pages(|p, _| p.marked(page, text, false));
    }

    /// Page `id`, whose opening is the first one, asks its question `ask`.
    #[cfg(test)]
    pub(crate) fn ask_for_test(&self, id: i64, ask: u64, question: Question) {
        let page = Page { id, run: 1 };
        self.pages(|p, _| p.asked(page, ask, "a.sk".to_string(), question));
    }

    #[cfg(test)]
    pub(crate) fn question_for_test(&self, id: i64) -> Option<Arc<Asked>> {
        self.lock().pages.question(id)
    }

    /// The feed of a loaded page.
    pub fn feed(&self, id: i64) -> Option<Arc<Feed>> {
        self.lock().pages.feed(id)
    }

    /// Click, scroll, type, go back or load again.
    pub fn input(&self, id: i64, input: Input) -> Result<(), Refused> {
        self.pages(|p, now| p.input(id, input, now))
    }

    /// The files for the pages go to `dir`; what is there is deleted. Before
    /// the first page is loaded.
    pub fn files_in(&self, dir: PathBuf) {
        files::empty(&dir);
        let _ = self.files.set(dir);
    }

    /// A place for a file that answers question `ask` of page `id`.
    pub fn file_slot(&self, id: i64, ask: u64, name: &str) -> Result<Slot, NoSlot> {
        let dir = self.files.get().ok_or(NoSlot::NotAsked)?;
        if !files::has_room(free_bytes(dir)) {
            return Err(NoSlot::NoRoom);
        }
        self.lock().pages.file_slot(id, ask, dir, name)
    }

    /// The file is written. `false`: its question is over meanwhile.
    pub fn file_came(&self, id: i64, ask: u64, slot: &Slot) -> bool {
        self.lock().pages.file_came(id, ask, slot)
    }

    pub fn status(&self) -> Status {
        let now = self.now_ms();
        let inner = self.lock();
        Status {
            host: inner.host.clone(),
            starts: inner.starts,
            pages: inner.pages.status(now),
        }
    }

    fn set_host(&self, state: HostState) {
        self.lock().host = state;
    }

    fn wants_host(&self) -> bool {
        self.lock().pages.wants_host()
    }
}

/// A view's hold on the hand. Dropped, its line broke, unless it was
/// [`Self::given_back`].
pub struct InHand {
    host: Arc<WebHost>,
    pub page: i64,
    broken: bool,
    /// This view holds the mouse button down.
    pressed: bool,
}

impl InHand {
    /// As [`WebHost::input`]; a button it presses is let go when it ends.
    pub fn input(&mut self, input: Input) -> Result<(), Refused> {
        let (down, up) = (
            matches!(input, Input::Press { .. }),
            matches!(input, Input::Release { .. }),
        );
        let done = self.host.input(self.page, input);
        self.pressed = (self.pressed || (down && done.is_ok())) && !(up && done.is_ok());
        done
    }

    /// What the page asks now.
    pub fn question(&self) -> Option<Arc<Asked>> {
        self.host.lock().pages.question(self.page)
    }

    /// Answer question `number`; `false` when it is over or not answered so.
    pub fn answer(&self, number: u64, answer: Answer) -> bool {
        self.host.pages(|p, _| p.answer(self.page, number, answer))
    }

    /// Answer question `number` with the files that came for it.
    pub fn answer_files(&self, number: u64, files: &[u32]) -> bool {
        let answer = |p: &mut Pages, _| p.answer_files(self.page, number, files);
        self.host.pages(answer)
    }

    /// The page's marked text, when it changed since `number`.
    pub fn mark_since(&self, number: u64) -> Option<Marked> {
        self.host.lock().pages.mark_since(self.page, number)
    }

    /// The view was closed: nobody joins again.
    pub fn given_back(mut self) {
        self.broken = false;
    }
}

impl Drop for InHand {
    fn drop(&mut self) {
        let (page, broken, pressed) = (self.page, self.broken, self.pressed);
        self.host.pages(|p, now| {
            if pressed {
                p.let_go(page);
            }
            p.view_closed(page, broken, now);
        });
    }
}

/// A started host.
pub struct Started<R, W, P> {
    pub reader: R,
    pub writer: W,
    /// Dropping it ends the host and everything it started, at the latest.
    pub process: P,
}

/// The host's process.
#[async_trait::async_trait]
pub trait Process: Send + Sync {
    /// Open a texture the host names by its own handle.
    fn texture(&self, theirs: u64) -> Result<SharedTexture, String>;
    /// Who may use the pages' proxy: this process and what it started.
    fn guests(&self) -> Guests;
    /// End it with everything it started, and wait until that is so: the next
    /// host uses the same profile.
    async fn ended(self);
}

/// Starts hosts.
#[async_trait::async_trait]
pub trait Launch: Send {
    type Reader: AsyncRead + Unpin + Send;
    type Writer: AsyncWrite + Unpin + Send;
    type Process: Process;

    fn setup(&self) -> Setup;
    /// Whether CEF's files are there, which a start needs.
    fn has_cef(&self) -> bool;
    async fn get_cef(&mut self) -> Result<(), NoBundle>;
    async fn start(&mut self)
    -> Result<Started<Self::Reader, Self::Writer, Self::Process>, String>;
}

/// Why a session is over.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// No page is loaded.
    Idle,
    /// SongPlayer ends.
    Shutdown,
    /// To delete the logins ([`super::sign_out`]).
    SignOut,
    Failed(String),
}

/// What was waited for.
enum Done {
    Checked {
        page: Page,
        url: String,
        result: Result<String, Failure>,
        /// The port of the program on this PC that `url` names.
        local: Option<u16>,
    },
    /// With [`Pages::read_begins`].
    Stored(u64, Option<std::collections::BTreeMap<i64, WebPage>>),
}

async fn checked(page: Page, url: String, network: &dyn Network) -> Done {
    let mut local = None;
    let result = match check(&url, network).await {
        Ok(url) => {
            local = local_program(&url);
            Ok(url.to_string())
        }
        Err(AddressError::Refused(why)) => Err(Failure::Address(why)),
        Err(e @ AddressError::Own(_)) => {
            warn!(page = page.id, %e, "web host: an address could not be checked - not opened");
            Err(Failure::Unchecked)
        }
    };
    Done::Checked {
        page,
        url,
        result,
        local,
    }
}

async fn stored_pages(pool: &SqlitePool, began: u64) -> Done {
    let all = match stored::all(pool).await {
        Ok(all) => Some(all),
        Err(e) => {
            warn!(%e, "web host: the pages' settings could not be read - they stay as they are");
            None
        }
    };
    Done::Stored(began, all)
}

/// One host, from its start to its end.
struct Session<'a, W, P> {
    host: &'a WebHost,
    pool: &'a SqlitePool,
    network: &'static dyn Network,
    writer: W,
    process: &'a P,
    work: FuturesUnordered<BoxFuture<'a, Done>>,
    proxy: Proxy,
    reading_store: bool,
    hello: bool,
    /// Whether a page of this host came.
    page_came: bool,
}

impl<W: AsyncWrite + Unpin, P: Process> Session<'_, W, P> {
    async fn send(&mut self, command: &Command) -> Result<(), String> {
        let frame = command.frame()?;
        match timeout(SILENCE, write(&mut self.writer, &frame)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(format!("the pipe: {e}")),
            Err(_) => Err("the host takes no commands".to_string()),
        }
    }

    /// Do what the pages decided.
    async fn flush(&mut self) -> Result<(), String> {
        if !self.hello {
            return Ok(());
        }
        let todo = self.host.lock().pages.take_todo();
        for one in todo {
            match one {
                Do::Check { page, url } => {
                    let check = checked(page, url, self.network);
                    self.work.push(Box::pin(check));
                }
                Do::Send(command) => self.send(&command).await?,
            }
        }
        Ok(())
    }

    fn read_store(&mut self) {
        if begins_read(self.hello, &mut self.reading_store) {
            let began = self.host.lock().pages.read_begins();
            self.work.push(Box::pin(stored_pages(self.pool, began)));
        }
    }

    async fn done(&mut self, done: Done) -> Result<(), String> {
        match done {
            Done::Checked {
                page,
                url,
                result,
                local,
            } => {
                if let Some(port) = local {
                    info!(page = page.id, port, "web host: a page of a program here");
                    self.proxy.let_in(port);
                }
                if let Err(why) = &result {
                    warn!(
                        page = page.id,
                        ?why,
                        "web host: a page's address is refused"
                    );
                }
                self.host.pages(|p, now| p.checked(page, &url, result, now));
            }
            Done::Stored(began, all) => {
                self.reading_store = false;
                if let Some(all) = all {
                    self.host.pages(|p, now| p.stored(&all, began, now));
                }
            }
        }
        Ok(())
    }

    fn event(&mut self, event: Event) -> Result<(), String> {
        let host = self.host;
        let pages = |f: &mut dyn FnMut(&mut Pages, i64)| host.pages(|p, now| f(p, now));
        match event {
            Event::Hello {
                protocol,
                cef,
                sandbox,
            } => {
                if protocol != PROTOCOL {
                    return Err(format!(
                        "the host speaks protocol {protocol}, SongPlayer {PROTOCOL}"
                    ));
                }
                info!(cef, sandbox, "web host: the browser runs");
                self.hello = true;
                let now = self.host.now_ms();
                let mut inner = self.host.lock();
                inner.host = HostState::Running { cef };
                inner.starts += 1;
                inner.pages.host_started(now);
            }
            Event::Alive => {}
            Event::Loading { page } => pages(&mut |p, now| p.loading(page, now)),
            Event::Committed { page } => {
                pages(&mut |p, now| p.committed(page, now));
                self.page_came = true;
            }
            Event::Loaded { page, status } => {
                info!(page = page.id, status, "web host: a page is there");
                pages(&mut |p, now| p.loaded(page, status, now));
            }
            Event::LoadFailed { page, code, server } => {
                let why = self.proxy.why(&server, code);
                warn!(page = page.id, code, ?why, "web host: a page did not load");
                pages(&mut |p, now| p.failed(page, why, now));
            }
            Event::GivenUp { page } => {
                info!(page = page.id, "web host: a navigation brought no page");
                pages(&mut |p, now| p.given_up(page, now));
            }
            Event::Crashed { page, code } => {
                warn!(page = page.id, code, "web host: a page's process ended");
                pages(&mut |p, now| p.crashed(page, false, now));
            }
            Event::Closed { page } => pages(&mut |p, now| p.crashed(page, true, now)),
            Event::OpenFailed { page } => {
                warn!(page = page.id, "web host: the browser opened no page");
                pages(&mut |p, now| p.not_opened(page, now));
            }
            Event::Textures { page, textures } => {
                let feed = self.host.lock().pages.feed_of(page);
                let Some(feed) = feed else {
                    return Ok(()); // closed meanwhile
                };
                let ours = textures.handles.iter().map(|h| self.process.texture(*h));
                match ours.collect::<Result<_, _>>() {
                    Ok(ours) => feed.textures(TextureSet {
                        set: textures.set,
                        width: textures.width,
                        height: textures.height,
                        pixels: textures.pixels,
                        adapter: textures.adapter,
                        textures: ours,
                    }),
                    Err(e) => warn!(page = page.id, e, "web host: a page's textures"),
                }
            }
            Event::Picture { page, picture } => {
                let feed = self.host.lock().pages.feed_of(page);
                if let Some(feed) = feed {
                    // Without its textures (said above) it is not shown.
                    feed.picture(picture);
                }
            }
            Event::Marked { page, text, cut } => {
                self.host.lock().pages.marked(page, &text, cut);
            }
            Event::Asked {
                page,
                ask,
                server,
                question,
            } => {
                let kind = question.kind();
                if self.host.pages(|p, _| p.asked(page, ask, server, question)) {
                    info!(page = page.id, kind, "web host: a page asks its view");
                }
            }
            Event::AskOver { page, ask } => pages(&mut |p, _| p.ask_over(page, ask)),
            Event::Refused { page, what } => {
                info!(page = page.id, what, "web host: a page did not get this");
            }
            Event::Problem { text } => warn!(text, "web host: the host reports a problem"),
        }
        Ok(())
    }

    fn frame(&mut self, frame: FromHost) -> Result<(), String> {
        match frame {
            FromHost::Event(event) => self.event(event),
            FromHost::Sound(sound) => {
                let feed = self.host.lock().pages.feed_of(sound.page);
                if let Some(feed) = feed {
                    feed.sound(sound);
                }
                Ok(())
            }
        }
    }
}

/// Serve one started host until it ends.
async fn session<R, W, P>(
    host: &WebHost,
    pool: &SqlitePool,
    network: &'static dyn Network,
    (reader, writer): (R, W),
    process: &P,
    setup: Setup,
    shutdown: &mut broadcast::Receiver<()>,
) -> End
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
    P: Process,
{
    let proxy = match Proxy::start(network, process.guests()).await {
        Ok(proxy) => proxy,
        Err(e) => return End::Failed(format!("the pages' proxy: {e}")),
    };
    let port = proxy.port();
    let mut session = Session {
        host,
        pool,
        network,
        writer,
        process,
        work: FuturesUnordered::new(),
        proxy,
        reading_store: false,
        hello: false,
        page_came: false,
    };
    let own = match network.own() {
        Ok(own) => own,
        Err(e) => return End::Failed(format!("this PC's own addresses: {e}")),
    };
    let start = Command::Start {
        protocol: PROTOCOL,
        profile_dir: setup.profile,
        log_dir: setup.logs,
        reach: Reach {
            pages_port: None,
            own,
        },
        proxy: port,
        gpu: setup.gpu,
    };
    if let Err(e) = session.send(&start).await {
        return End::Failed(e);
    }
    // A stream, so that a frame half read is not lost to another arm.
    let mut frames = pin!(stream::unfold(reader, |mut reader| async {
        let frame = read_from_host(&mut reader).await;
        Some((frame, reader))
    }));
    let mut tick = interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut store = interval(STORED_EVERY);
    store.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut heard = Instant::now();
    let end = loop {
        let step = tokio::select! {
            frame = frames.next() => {
                heard = Instant::now();
                match frame {
                    Some(Ok(frame)) => session.frame(frame),
                    Some(Err(e)) => Err(lost(&e)),
                    None => Err("the host's pipe ended".to_string()),
                }
            }
            Some(done) = session.work.next() => session.done(done).await,
            _ = host.wake.notified() => Ok(()),
            _ = store.tick() => {
                session.read_store();
                Ok(())
            }
            _ = tick.tick() => {
                let most = match (session.hello, session.page_came) {
                    (false, _) => HELLO_WAIT,
                    (true, false) => FIRST_PAGE_WAIT,
                    (true, true) => SILENCE,
                };
                if heard.elapsed() >= most {
                    Err(format!("the host said nothing for {} s", most.as_secs()))
                } else {
                    host.pages(Pages::tick);
                    Ok(())
                }
            }
            _ = shutdown.recv() => break End::Shutdown,
        };
        if let Err(e) = step {
            return End::Failed(e);
        }
        if host.wants_sign_out() {
            break End::SignOut;
        }
        if !host.wants_host() {
            break End::Idle;
        }
        if let Err(e) = session.flush().await {
            return End::Failed(e);
        }
    };
    if session.send(&Command::Quit).await.is_ok() {
        let ended = async { while let Some(Ok(_)) = frames.next().await {} };
        if timeout(QUIT_WAIT, ended).await.is_err() {
            warn!("web host: it did not end by itself - it is ended");
        }
    }
    end
}

fn lost(e: &WireError) -> String {
    match e {
        WireError::End => "the host ended".to_string(),
        e => e.to_string(),
    }
}

/// Get CEF ahead, once an item is a page and background jobs may start. When
/// to look again; `None`: no more.
async fn prepared<L: Launch>(
    host: &WebHost,
    pool: &SqlitePool,
    launch: &mut L,
    tries: &mut Tries,
    wanted: &Tries,
) -> Option<Instant> {
    if launch.has_cef() {
        return None;
    }
    // It would only be a page's failed try again.
    if wanted.refused(Instant::now()).is_some() {
        return wanted.again();
    }
    let later = Some(Instant::now() + PAGE_ITEMS_EVERY);
    match stored::any(pool).await {
        Ok(true) => {}
        Ok(false) => return later,
        Err(e) => {
            warn!(%e, "web host: whether an item is a page is not known");
            return later;
        }
    }
    if background_hold::holds(pool, Job::WebBrowser).await {
        return later;
    }
    host.set_host(HostState::Starting);
    if let Err(why) = get_cef(host, launch).await {
        warn!(%why, "web host: CEF is not there yet");
        tries.failed(&why, Instant::now());
    }
    tries.again()
}

/// Get CEF; the pages that wait for it say so meanwhile. That can take
/// minutes and no host runs, so logins are deleted meanwhile too.
async fn get_cef<L: Launch>(host: &WebHost, launch: &mut L) -> Result<(), NoBundle> {
    host.lock().pages.getting(true);
    let profile = launch.setup().profile;
    let got = {
        let mut got = pin!(launch.get_cef());
        loop {
            tokio::select! {
                got = &mut got => break got,
                _ = host.wake.notified() => host.delete_logins(&profile).await,
            }
        }
    };
    // It took wake-ups that were not for it.
    host.wake.notify_one();
    host.lock().pages.getting(false);
    got
}

/// Start a host for a page that is wanted now. CEF is got at once when only
/// the tries ahead failed; after an own one failed, `tries` waits.
async fn started<L: Launch>(
    host: &WebHost,
    launch: &mut L,
    tries: &mut Tries,
) -> Result<Started<L::Reader, L::Writer, L::Process>, String> {
    if !launch.has_cef() {
        if let Some(why) = tries.refused(Instant::now()) {
            return Err(why.to_string());
        }
        if let Err(why) = get_cef(host, launch).await {
            tries.failed(&why, Instant::now());
            return Err(why.to_string());
        }
    }
    launch.start().await
}

/// The state while no page is loaded: off, or why there is no browser.
fn idle(has_cef: bool, tries: [&Tries; 2]) -> HostState {
    let why = tries.into_iter().find_map(Tries::why);
    match why.filter(|_| !has_cef) {
        Some(why) => HostState::Waiting {
            reason: why.to_string(),
        },
        None => HostState::Off,
    }
}

/// Keep a host running while a page is loaded, until `shutdown`.
pub async fn run<L: Launch>(
    host: Arc<WebHost>,
    pool: SqlitePool,
    network: &'static dyn Network,
    mut launch: L,
    mut shutdown: broadcast::Receiver<()>,
) {
    let mut failures = 0;
    // When it is looked whether CEF is needed; `None`: it is there.
    let mut prepare = Some(Instant::now());
    let (mut ahead, mut wanted) = (Tries::default(), Tries::default());
    loop {
        host.delete_logins(&launch.setup().profile).await;
        while !host.wants_host() {
            if prepare.is_some_and(|at| Instant::now() >= at) {
                prepare = tokio::select! {
                    next = prepared(&host, &pool, &mut launch, &mut ahead, &wanted) => next,
                    _ = shutdown.recv() => return,
                };
            }
            host.set_host(idle(launch.has_cef(), [&wanted, &ahead]));
            tokio::select! {
                _ = host.wake.notified() => {
                    host.delete_logins(&launch.setup().profile).await;
                }
                () = async { sleep_until(prepare.unwrap_or_else(Instant::now)).await },
                    if prepare.is_some() => {}
                _ = shutdown.recv() => return,
            }
        }
        host.set_host(HostState::Starting);
        let mut ran = Duration::ZERO;
        let started = tokio::select! {
            started = started(&host, &mut launch, &mut wanted) => started,
            _ = shutdown.recv() => return,
        };
        let end = match started {
            Ok(started) => {
                let since = Instant::now();
                let setup = launch.setup();
                let Started {
                    reader,
                    writer,
                    process,
                } = started;
                let pipe = (reader, writer);
                let end =
                    session(&host, &pool, network, pipe, &process, setup, &mut shutdown).await;
                process.ended().await;
                ran = since.elapsed();
                end
            }
            Err(e) => End::Failed(e),
        };
        let why = match &end {
            End::Failed(reason) => Some(reason.clone()),
            End::Idle | End::Shutdown | End::SignOut => None,
        };
        let now = host.now_ms();
        host.lock().pages.host_ended(why, now);
        let reason = match end {
            End::Shutdown => return,
            End::Idle => {
                info!("web host: no page is loaded - ended");
                failures = 0;
                continue;
            }
            End::SignOut => {
                host.lock().pages.signed_out(now);
                continue;
            }
            End::Failed(reason) => reason,
        };
        let (count, wait) = rest_after(failures, ran);
        failures = count;
        warn!(
            reason,
            failures,
            wait_s = wait.as_secs(),
            "web host: it is started again"
        );
        host.set_host(HostState::Waiting { reason });
        let rested = async {
            while !host.wants_sign_out() {
                host.wake.notified().await;
            }
        };
        tokio::select! {
            () = sleep(wait) => {}
            () = rested => {}
            _ = shutdown.recv() => return,
        }
    }
}

/// One read of the store at a time, and none before the browser runs.
fn begins_read(hello: bool, reading: &mut bool) -> bool {
    hello && !std::mem::replace(reading, true)
}

/// [`after_host_end`] in the clock's own units: the failures in a row, and how
/// long the next start waits.
fn rest_after(failures: u32, ran: Duration) -> (u32, Duration) {
    let (count, wait) = after_host_end(failures, (ran.as_nanos() / 100) as i64);
    (count, Duration::from_nanos(wait.max(0) as u64 * 100))
}

#[cfg(test)]
#[path = "client_browser_tests.rs"]
mod browser_tests;
#[cfg(test)]
#[path = "client_tests.rs"]
pub(super) mod tests;
