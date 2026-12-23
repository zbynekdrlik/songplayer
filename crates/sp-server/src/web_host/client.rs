//! SongPlayer's side of the page host (#415): starts the host while a page
//! is loaded, tells it what [`Pages`] decided, takes what it reports, and
//! starts it again when it ended or hangs.
//!
//! - One task ([`run`]) owns the host. Everybody else changes [`Pages`]
//!   through [`WebHost`] and wakes the task.
//! - The address of every open, and the name behind every request of every
//!   page (each redirect too), is judged by `presentation::web_address`.
//! - The settings come from the store, read each [`STORED_EVERY`] while a page
//!   is loaded: an edit is applied and a removed page closed, whoever made it.
//! - Nothing waits for a hanging host: no word for [`SILENCE`], or a write it
//!   does not take in that time, ends it. The next one starts after the wait
//!   of the ASIO host (`audio_host::restart`: 2, 10, 30, 60 s).
//! - An address is never logged: it can hold a room's password.

use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use futures::stream::{self, FuturesUnordered, StreamExt};
use sp_core::web_page::{WebPage, WebPageError};
use sp_web::protocol::{
    Command, Event, FromHost, Input, PROTOCOL, Page, WireError, read_from_host, write,
};
use sp_web::reach::Reach;
use sp_web::switches::Gpu;
use sqlx::SqlitePool;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, broadcast};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, timeout};
use tracing::{info, warn};

use super::feed::{Feed, SharedTexture, TextureSet};
use super::pages::{Do, Failure, Full, PageStatus, Pages, Refused, Why};
use super::stored;
use crate::audio_host::restart::after_host_end;
use crate::presentation::web_address::{AddressError, Network, check};

/// A host that says nothing for this long hangs.
pub const SILENCE: Duration = Duration::from_secs(3);
/// From the start of its process to the running browser.
pub const HELLO_WAIT: Duration = Duration::from_secs(60);
/// How long a host may take to close its pages (it gives them 3 s), write the
/// logins and end.
const QUIT_WAIT: Duration = Duration::from_secs(6);
const TICK: Duration = Duration::from_millis(250);
pub const STORED_EVERY: Duration = Duration::from_secs(1);
/// Reasons of refused origins that are remembered.
const MAX_REFUSED: usize = 200;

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
        }
    }
}

impl WebHost {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// The program shows no page any more.
    pub fn leave_program(&self) {
        self.pages(Pages::leave_program);
    }

    /// Click, scroll, type, go back or load again.
    pub fn input(&self, id: i64, input: Input) -> Result<(), Refused> {
        self.pages(|p, now| p.input(id, input, now))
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

/// A started host.
pub struct Started<R, W, P> {
    pub reader: R,
    pub writer: W,
    /// Dropping it ends the host and everything it started.
    pub process: P,
}

/// The host's process.
pub trait Process: Send + Sync {
    /// Open a texture the host names by its own handle.
    fn texture(&self, theirs: u64) -> Result<SharedTexture, String>;
}

/// Starts hosts.
#[async_trait::async_trait]
pub trait Launch: Send {
    type Reader: AsyncRead + Unpin + Send;
    type Writer: AsyncWrite + Unpin + Send;
    type Process: Process;

    /// The browser's profile and the folder of its logs.
    fn folders(&self) -> (PathBuf, PathBuf);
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
    Failed(String),
}

/// What was waited for.
enum Done {
    Checked {
        page: Page,
        url: String,
        result: Result<String, Failure>,
    },
    Asked {
        ask: u64,
        origin: String,
        result: Result<(), WebPageError>,
    },
    Stored(Option<std::collections::BTreeMap<i64, WebPage>>),
}

async fn checked(page: Page, url: String, network: &dyn Network) -> Done {
    let result = match check(&url, network).await {
        Ok(url) => Ok(url.to_string()),
        Err(AddressError::Refused(why)) => Err(Failure::Address(why)),
        Err(e @ AddressError::Own(_)) => {
            warn!(page = page.id, %e, "web host: an address could not be checked - not opened");
            Err(Failure::Unchecked)
        }
    };
    Done::Checked { page, url, result }
}

async fn asked(ask: u64, origin: String, network: &dyn Network) -> Done {
    let result = match check(&origin, network).await {
        Ok(_) => Ok(()),
        Err(AddressError::Refused(why)) => Err(why),
        Err(e @ AddressError::Own(_)) => {
            warn!(%e, "web host: a request could not be checked - refused");
            Err(WebPageError::ThisPc)
        }
    };
    Done::Asked {
        ask,
        origin,
        result,
    }
}

async fn stored_pages(pool: &SqlitePool) -> Done {
    Done::Stored(match stored::all(pool).await {
        Ok(all) => Some(all),
        Err(e) => {
            warn!(%e, "web host: the pages' settings could not be read - they stay as they are");
            None
        }
    })
}

/// One host, from its start to its end.
struct Session<'a, W, P> {
    host: &'a WebHost,
    pool: &'a SqlitePool,
    network: &'a dyn Network,
    writer: W,
    process: P,
    work: FuturesUnordered<BoxFuture<'a, Done>>,
    /// Why an origin was refused, for the page that wanted to go there.
    refused: HashMap<String, WebPageError>,
    reading_store: bool,
    hello: bool,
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
        if self.hello && !std::mem::replace(&mut self.reading_store, true) {
            self.work.push(Box::pin(stored_pages(self.pool)));
        }
    }

    async fn done(&mut self, done: Done) -> Result<(), String> {
        match done {
            Done::Checked { page, url, result } => {
                if let Err(why) = &result {
                    warn!(
                        page = page.id,
                        ?why,
                        "web host: a page's address is refused"
                    );
                }
                self.host.pages(|p, now| p.checked(page, &url, result, now));
            }
            Done::Asked {
                ask,
                origin,
                result,
            } => {
                let allowed = result.is_ok();
                if let Err(why) = result {
                    // The origin has no path: no password can be in it.
                    warn!(origin, ?why, "web host: a page's request is refused");
                    if self.refused.len() >= MAX_REFUSED {
                        self.refused.clear();
                    }
                    self.refused.insert(origin, why);
                }
                self.send(&Command::Answer { ask, allowed }).await?;
            }
            Done::Stored(all) => {
                self.reading_store = false;
                if let Some(all) = all {
                    self.host.pages(|p, now| p.stored(&all, now));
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
            Event::Loaded { page, status } => {
                info!(page = page.id, status, "web host: a page is there");
                pages(&mut |p, now| p.loaded(page, status, now));
            }
            Event::LoadFailed { page, code } => {
                warn!(page = page.id, code, "web host: a page did not load");
                pages(&mut |p, now| p.failed(page, Failure::Network(code), now));
            }
            Event::Blocked { page, origin } => {
                let why = match self.refused.get(&origin) {
                    Some(why) => *why,
                    None if origin.is_empty() => WebPageError::Scheme,
                    None => WebPageError::ThisPc,
                };
                pages(&mut |p, now| p.failed(page, Failure::Address(why), now));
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
            Event::Ask { ask, origin } => {
                let ask = asked(ask, origin, self.network);
                self.work.push(Box::pin(ask));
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
    network: &dyn Network,
    started: Started<R, W, P>,
    folders: (PathBuf, PathBuf),
    shutdown: &mut broadcast::Receiver<()>,
) -> End
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
    P: Process,
{
    let Started {
        reader,
        writer,
        process,
    } = started;
    let mut session = Session {
        host,
        pool,
        network,
        writer,
        process,
        work: FuturesUnordered::new(),
        refused: HashMap::new(),
        reading_store: false,
        hello: false,
    };
    let own = match network.own() {
        Ok(own) => own,
        Err(e) => return End::Failed(format!("this PC's own addresses: {e}")),
    };
    let start = Command::Start {
        protocol: PROTOCOL,
        profile_dir: folders.0,
        log_dir: folders.1,
        reach: Reach {
            pages_port: None,
            own,
        },
        gpu: Gpu::Auto,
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
                let most = if session.hello { SILENCE } else { HELLO_WAIT };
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

/// Keep a host running while a page is loaded, until `shutdown`.
pub async fn run<L: Launch>(
    host: Arc<WebHost>,
    pool: SqlitePool,
    network: &dyn Network,
    mut launch: L,
    mut shutdown: broadcast::Receiver<()>,
) {
    let mut failures = 0;
    loop {
        while !host.wants_host() {
            host.set_host(HostState::Off);
            tokio::select! {
                _ = host.wake.notified() => {}
                _ = shutdown.recv() => return,
            }
        }
        host.set_host(HostState::Starting);
        let mut ran = Duration::ZERO;
        let started = tokio::select! {
            started = launch.start() => started,
            _ = shutdown.recv() => return,
        };
        let end = match started {
            Ok(started) => {
                let since = Instant::now();
                let folders = launch.folders();
                let end = session(&host, &pool, network, started, folders, &mut shutdown).await;
                ran = since.elapsed();
                end
            }
            Err(e) => End::Failed(e),
        };
        let now = host.now_ms();
        host.lock().pages.host_ended(now);
        let reason = match end {
            End::Shutdown => return,
            End::Idle => {
                info!("web host: no page is loaded - ended");
                failures = 0;
                continue;
            }
            End::Failed(reason) => reason,
        };
        let (count, wait) = after_host_end(failures, (ran.as_nanos() / 100) as i64);
        failures = count;
        let wait = Duration::from_nanos(wait.max(0) as u64 * 100);
        warn!(
            reason,
            failures,
            wait_s = wait.as_secs(),
            "web host: it is started again"
        );
        host.set_host(HostState::Waiting { reason });
        tokio::select! {
            () = sleep(wait) => {}
            _ = shutdown.recv() => return,
        }
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
