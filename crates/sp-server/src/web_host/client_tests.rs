//! Tests of the client against a host of the test's own, over an in-memory
//! pipe and tokio's paused clock (#415). The store is not asked for time: see
//! [`hold_time`].

use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};

use sp_core::web_page::WebPageError;
use sp_web::protocol::{Picture, Pixels, Sound, Textures, View, read_command};
use sp_web::switches::Gpu;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf};
use tokio::sync::mpsc;

use super::*;
use crate::web_host::pages::State;

/// `bad.sk` leads to this PC, `gone.sk` nowhere, all others to the network.
struct Net;

#[async_trait::async_trait]
impl Network for Net {
    fn own(&self) -> std::io::Result<Vec<IpAddr>> {
        Ok(vec!["10.77.9.21".parse().unwrap()])
    }

    async fn resolve(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        Ok(match host {
            "bad.sk" => vec!["10.77.9.21".parse().unwrap()],
            "gone.sk" => Vec::new(),
            _ => vec!["192.0.2.7".parse().unwrap()],
        })
    }
}

/// Counts the hosts that were ended and waited for.
struct FakeProcess(Arc<AtomicU64>);

#[async_trait::async_trait]
impl Process for FakeProcess {
    async fn ended(self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn guests(&self) -> Guests {
        Arc::new(|_, _| Ok(true))
    }

    fn texture(&self, theirs: u64) -> Result<SharedTexture, String> {
        if theirs == 0 {
            return Err("no such handle".to_string());
        }
        #[cfg(not(windows))]
        return Ok(theirs + 1000);
        #[cfg(windows)]
        return std::fs::File::open("NUL")
            .map(Into::into)
            .map_err(|e| e.to_string());
    }
}

/// The host's end of the pipe.
pub(in crate::web_host) struct Host {
    reader: ReadHalf<DuplexStream>,
    writer: WriteHalf<DuplexStream>,
    profile: PathBuf,
    proxy: u16,
}

impl Host {
    /// Ask the proxy for a tunnel; the start of its answer.
    async fn connect(&self, server: &str) -> String {
        let proxy = (std::net::Ipv4Addr::LOCALHOST, self.proxy);
        let mut stream = tokio::net::TcpStream::connect(proxy).await.unwrap();
        let ask = format!("CONNECT {server} HTTP/1.1\r\nHost: {server}\r\n\r\n");
        stream.write_all(ask.as_bytes()).await.unwrap();
        let mut answer = [0; 12];
        stream.read_exact(&mut answer).await.unwrap();
        String::from_utf8_lossy(&answer).to_string()
    }

    pub(in crate::web_host) async fn next(&mut self) -> Command {
        let next = read_command(&mut self.reader);
        timeout(Duration::from_secs(60), next)
            .await
            .expect("a command")
            .unwrap()
    }

    pub(in crate::web_host) async fn say(&mut self, event: Event) {
        write(&mut self.writer, &event.frame().unwrap())
            .await
            .unwrap();
    }

    /// The start until the browser runs.
    pub(in crate::web_host) async fn hello(&mut self) {
        let Command::Start {
            protocol,
            profile_dir,
            log_dir,
            reach,
            proxy,
            gpu,
        } = self.next().await
        else {
            panic!("no start");
        };
        assert_eq!(protocol, PROTOCOL);
        assert_eq!(profile_dir, self.profile);
        assert_eq!(log_dir, std::path::Path::new("/logs"));
        assert_eq!(gpu, Gpu::Warp);
        assert_eq!(reach.own, ["10.77.9.21".parse::<IpAddr>().unwrap()]);
        assert_eq!(reach.pages_port, None);
        self.proxy = proxy;
        self.say(Event::Hello {
            protocol: PROTOCOL,
            cef: "150".into(),
            sandbox: true,
        })
        .await;
    }

    pub(in crate::web_host) async fn opened(&mut self) -> (Page, String, View) {
        match self.next().await {
            Command::Open {
                page, url, view, ..
            } => (page, url, view),
            other => panic!("{other:?}"),
        }
    }
}

struct FakeLaunch {
    profile: PathBuf,
    hosts: mpsc::UnboundedSender<Host>,
    /// Why the first starts fail, the first one last.
    failing: Vec<String>,
    ended: Arc<AtomicU64>,
    has_cef: bool,
    /// How often CEF was got, and why that fails, the first one last.
    got: Arc<AtomicU64>,
    no_cef: Vec<NoBundle>,
    /// Getting CEF does not end.
    slow: bool,
    web: Arc<WebHost>,
    /// What the pages said while CEF was got.
    said: Arc<std::sync::Mutex<Vec<Option<String>>>>,
}

#[async_trait::async_trait]
impl Launch for FakeLaunch {
    type Reader = ReadHalf<DuplexStream>;
    type Writer = WriteHalf<DuplexStream>;
    type Process = FakeProcess;

    fn setup(&self) -> Setup {
        Setup {
            profile: self.profile.clone(),
            logs: "/logs".into(),
            gpu: Gpu::Warp,
        }
    }

    fn has_cef(&self) -> bool {
        self.has_cef
    }

    async fn get_cef(&mut self) -> Result<(), NoBundle> {
        self.got.fetch_add(1, Ordering::Relaxed);
        let pages = self.web.status().pages.into_iter();
        self.said.lock().unwrap().extend(pages.map(|p| p.reason));
        if self.slow {
            std::future::pending::<()>().await;
        }
        if let Some(why) = self.no_cef.pop() {
            return Err(why);
        }
        self.has_cef = true;
        Ok(())
    }

    async fn start(&mut self) -> Result<Started<Self::Reader, Self::Writer, FakeProcess>, String> {
        assert!(self.has_cef);
        if let Some(why) = self.failing.pop() {
            return Err(why);
        }
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (reader, writer) = tokio::io::split(theirs);
        let _ = self.hosts.send(Host {
            reader,
            writer,
            profile: self.profile.clone(),
            proxy: 0,
        });
        let (reader, writer) = tokio::io::split(ours);
        Ok(Started {
            reader,
            writer,
            process: FakeProcess(self.ended.clone()),
        })
    }
}

pub(in crate::web_host) struct Rig {
    /// The browser's folder is `web-profile` in it.
    pub(in crate::web_host) data: tempfile::TempDir,
    pub(in crate::web_host) web: Arc<WebHost>,
    pub(in crate::web_host) pool: SqlitePool,
    pub(in crate::web_host) hosts: mpsc::UnboundedReceiver<Host>,
    pub(in crate::web_host) end: broadcast::Sender<()>,
    pub(in crate::web_host) task: tokio::task::JoinHandle<()>,
    pub(in crate::web_host) pages: Vec<(i64, WebPage)>,
    pub(in crate::web_host) ended: Arc<AtomicU64>,
    pub(in crate::web_host) got: Arc<AtomicU64>,
    pub(in crate::web_host) said: Arc<std::sync::Mutex<Vec<Option<String>>>>,
}

/// SongPlayer with the pages `urls` in its store; `failing` starts fail
/// first. The client runs on the real clock of a test that never waits long.
pub(in crate::web_host) async fn rig(urls: &[&str], failing: &[&str]) -> Rig {
    rig_of(urls, failing, &[], false).await
}

/// With CEF's failing downloads, and the background jobs `held`.
async fn rig_of(urls: &[&str], failing: &[&str], no_cef: &[NoBundle], held: bool) -> Rig {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    let id = crate::presentation::store::create(&pool, "a")
        .await
        .unwrap();
    let mut pages = Vec::new();
    for url in urls {
        let page = WebPage {
            url: url.to_string(),
            ..WebPage::default()
        };
        let (item, _) = crate::presentation::store::add_web_page(&pool, id, "t", &page, 1)
            .await
            .unwrap();
        pages.push(stored::of_item(&pool, id, item).await.unwrap().unwrap());
    }
    if held {
        background_hold::hold_for_a_minute(&pool).await;
    }
    let web = Arc::<WebHost>::default();
    let (tell, hosts) = mpsc::unbounded_channel();
    let (end, shutdown) = broadcast::channel(1);
    let failing = failing.iter().rev().map(ToString::to_string).collect();
    let ended = Arc::<AtomicU64>::default();
    let got = Arc::<AtomicU64>::default();
    let said = Arc::<std::sync::Mutex<Vec<Option<String>>>>::default();
    let data = tempfile::tempdir().unwrap();
    let launch = FakeLaunch {
        profile: data.path().join("web-profile"),
        web: web.clone(),
        said: said.clone(),
        hosts: tell,
        failing,
        ended: ended.clone(),
        has_cef: false,
        got: got.clone(),
        slow: false,
        no_cef: no_cef.iter().rev().cloned().collect(),
    };
    let task = tokio::spawn(run(web.clone(), pool.clone(), &Net, launch, shutdown));
    Rig {
        data,
        web,
        pool,
        hosts,
        end,
        task,
        pages,
        ended,
        got,
        said,
    }
}

impl Rig {
    pub(in crate::web_host) fn load(&self, n: usize, why: Why) -> Arc<Feed> {
        let (id, page) = &self.pages[n];
        self.web.load(*id, page, why).unwrap()
    }

    pub(in crate::web_host) async fn host(&mut self) -> Host {
        let next = timeout(Duration::from_secs(60), self.hosts.recv());
        next.await.expect("a host").unwrap()
    }

    fn state(&self, n: usize) -> Option<State> {
        let pages = self.web.status().pages;
        pages
            .iter()
            .find(|p| p.id == self.pages[n].0)
            .map(|p| p.state)
    }

    /// Wait until page `n` is in `state`.
    pub(in crate::web_host) async fn until(&self, n: usize, state: State) {
        self.until_that(&format!("{state:?}"), || self.state(n) == Some(state))
            .await;
    }

    pub(in crate::web_host) async fn until_that(&self, what: &str, f: impl Fn() -> bool) {
        for _ in 0..3_000 {
            if f() {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("not {what}: {:?}", self.web.status().host);
    }
}

pub(in crate::web_host) const READY: State = State::Ready { http_status: 200 };

#[tokio::test]
async fn a_page_is_opened_shown_and_closed_with_its_host() {
    let mut rig = rig(&["https://a.sk/x?pw=1"], &[]).await;
    assert_eq!(rig.web.status().host, HostState::Off);
    let feed = rig.load(0, Why::Live(9));
    let mut host = rig.host().await;
    assert_eq!(rig.web.status().host, HostState::Starting);
    host.hello().await;
    let (page, url, view) = host.opened().await;
    assert_eq!(
        (page.id, url.as_str()),
        (rig.pages[0].0, "https://a.sk/x?pw=1")
    );
    assert_eq!((view.width, view.height), (1920, 1080));
    let status = rig.web.status();
    assert_eq!(status.host, HostState::Running { cef: "150".into() });
    assert_eq!(status.starts, 1);
    host.say(Event::Loading { page }).await;
    host.say(Event::Committed { page }).await;
    host.say(Event::Loaded { page, status: 200 }).await;
    rig.until(0, READY).await;
    host.say(Event::Committed { page }).await;
    rig.until(0, State::Loading).await;
    let textures = |set, handles| Event::Textures {
        page,
        textures: Textures {
            set,
            width: 1920,
            height: 1080,
            pixels: Pixels::Bgra8,
            adapter: 5,
            handles,
        },
    };
    let picture = |set| Event::Picture {
        page,
        picture: Picture {
            set,
            slot: 1,
            at_100ns: 77,
        },
    };
    host.say(textures(1, vec![7, 8])).await;
    host.say(picture(1)).await;
    // A set that cannot be opened is said, and its pictures are not shown.
    host.say(textures(2, vec![0, 8])).await;
    host.say(picture(2)).await;
    let sound = Sound {
        page,
        at_100ns: 9,
        samples: vec![0.5, -0.5],
    };
    write(&mut host.writer, &sound.frame().unwrap())
        .await
        .unwrap();
    let counted = || feed.counts().sound_blocks == 1;
    rig.until_that("a block of sound", counted).await;
    let shown = feed.shown().unwrap();
    assert_eq!((shown.textures.set, shown.slot, shown.at_100ns), (1, 1, 77));
    #[cfg(not(windows))]
    assert_eq!(shown.textures.textures, [1007, 1008]);
    assert_eq!(feed.counts().pictures, 1);
    assert_eq!(feed.take_sound()[0], (9, vec![0.5, -0.5]));
    // Removed from its presentation: closed, and no page needs the host.
    sqlx::query("DELETE FROM presentation_items")
        .execute(&rig.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM web_pages")
        .execute(&rig.pool)
        .await
        .unwrap();
    assert_eq!(host.next().await, Command::Quit);
    drop(host);
    let off = || rig.web.status().host == HostState::Off;
    rig.until_that("off", off).await;
    assert_eq!(rig.ended.load(Ordering::Relaxed), 1);
    // The next page starts the next host, without a wait.
    rig.load(0, Why::Live(9));
    rig.host().await.hello().await;
}

#[tokio::test]
async fn an_address_that_leads_to_this_pc_never_reaches_the_host() {
    let mut rig = rig(
        &["http://bad.sk:8920/", "https://gone.sk/", "https://a.sk/"],
        &[],
    )
    .await;
    rig.load(0, Why::Live(9));
    rig.load(1, Why::Ahead);
    rig.load(2, Why::Ahead);
    let mut host = rig.host().await;
    host.hello().await;
    let (page, url, _) = host.opened().await;
    assert_eq!(url, "https://a.sk/", "the only one opened");
    let refused = |why| State::Failed(Failure::Address(why));
    rig.until(0, refused(WebPageError::ThisPc)).await;
    rig.until(1, refused(WebPageError::NotFound)).await;
    // A redirect to such a name: the browser finds the proxy closed there.
    for (server, code, why) in [
        ("bad.sk:8920", -111, Failure::Address(WebPageError::ThisPc)),
        (
            "gone.sk:443",
            -111,
            Failure::Address(WebPageError::NotFound),
        ),
        ("never-asked.sk:443", -111, Failure::Network(-111)),
    ] {
        host.say(Event::Loading { page }).await;
        rig.until(2, State::Loading).await;
        if !server.starts_with("never") {
            assert_eq!(host.connect(server).await, "HTTP/1.1 502");
        }
        let server = server.to_string();
        host.say(Event::LoadFailed { page, code, server }).await;
        rig.until(2, State::Failed(why)).await;
    }
}

#[tokio::test]
async fn a_page_of_a_program_here_lets_the_browser_reach_that_port() {
    let quiz = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = quiz.local_addr().unwrap().port();
    let mut rig = rig(&[&format!("http://127.0.0.1:{port}/live")], &[]).await;
    rig.load(0, Why::Live(9));
    let mut host = rig.host().await;
    host.hello().await;
    let (_, url, _) = host.opened().await;
    assert_eq!(url, format!("http://127.0.0.1:{port}/live"));
    let server = format!("127.0.0.1:{port}");
    assert_eq!(host.connect(&server).await, "HTTP/1.1 200");
    assert_eq!(host.connect("127.0.0.1:8920").await, "HTTP/1.1 502");
}

#[tokio::test]
async fn an_edit_in_the_store_reaches_the_loaded_page() {
    let mut rig = rig(&["https://a.sk/"], &[]).await;
    rig.load(0, Why::Clicked);
    let mut host = rig.host().await;
    host.hello().await;
    let (page, ..) = host.opened().await;
    sqlx::query("UPDATE web_pages SET zoom_percent = 150")
        .execute(&rig.pool)
        .await
        .unwrap();
    let view = View {
        width: 1920,
        height: 1080,
        zoom_percent: 150,
    };
    assert_eq!(host.next().await, Command::SetView { page, view });
    let input = Input::Click {
        x: 3,
        y: 4,
        count: 1,
    };
    rig.web.input(page.id, input.clone()).unwrap();
    assert_eq!(host.next().await, Command::Input { page, input });
}

#[tokio::test]
async fn a_page_that_ended_is_loaded_again_and_a_closed_one_opened() {
    let mut rig = rig(&["https://a.sk/"], &[]).await;
    rig.load(0, Why::Live(9));
    let mut host = rig.host().await;
    host.hello().await;
    let (page, ..) = host.opened().await;
    host.say(Event::Crashed { page, code: -1 }).await;
    rig.until(0, State::Crashed).await;
    let url = "https://a.sk/".to_string();
    assert_eq!(host.next().await, Command::Navigate { page, url });
    host.say(Event::GivenUp { page }).await;
    rig.until(0, State::Failed(Failure::NotAPage)).await;
    host.say(Event::Loading { page }).await;
    rig.until(0, State::Loading).await;
    host.say(Event::LoadFailed {
        page,
        code: -102,
        server: "a.sk:443".into(),
    })
    .await;
    rig.until(0, State::Failed(Failure::Network(-102))).await;
    host.say(Event::Closed { page }).await;
    rig.until(0, State::Crashed).await;
    // The second crash waits longer; words keep the host alive meanwhile.
    for _ in 0..4 {
        host.say(Event::Alive).await;
        sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(host.opened().await.0, page);
    host.say(Event::OpenFailed { page }).await;
    rig.until(0, State::Failed(Failure::NotOpened)).await;
}

#[tokio::test]
async fn a_page_says_that_the_browser_is_being_fetched() {
    // Held background jobs: only the wanted page gets the browser.
    let mut rig = rig_of(&["https://a.sk/"], &[], &[], true).await;
    rig.load(0, Why::Live(9));
    let mut host = rig.host().await;
    host.hello().await;
    host.opened().await;
    let said = rig.said.lock().unwrap().clone();
    assert_eq!(said, [Some(crate::web_host::pages::GETTING_SK.to_string())]);
    let page = rig.web.status().pages.remove(0);
    assert_eq!((page.state, page.reason), (State::Loading, None));
}

#[tokio::test]
async fn a_host_that_ends_hangs_or_speaks_another_protocol_is_replaced() {
    let mut rig = rig(&["https://a.sk/"], &["no CEF"]).await;
    rig.load(0, Why::Live(9));
    let waiting = |rig: &Rig, text: &str| match rig.web.status().host {
        HostState::Waiting { reason } => reason.contains(text),
        _ => false,
    };
    rig.until_that("waiting", || waiting(&rig, "no CEF")).await;
    let down = Some(State::Failed(Failure::Browser));
    assert_eq!(rig.state(0), down);
    // It ends by itself.
    let mut host = rig.host().await;
    host.hello().await;
    let (first, ..) = host.opened().await;
    drop(host);
    rig.until_that("ended", || waiting(&rig, "ended")).await;
    assert_eq!(rig.state(0), down);
    // It says nothing any more.
    let mut host = rig.host().await;
    host.hello().await;
    let (second, ..) = host.opened().await;
    assert_eq!(first.id, second.id);
    assert_ne!(first.run, second.run);
    host.say(Event::Committed { page: second }).await;
    rig.until_that("hung", || waiting(&rig, "said nothing for 3 s"))
        .await;
    // It is from another build.
    drop(host);
    let mut host = rig.host().await;
    host.next().await;
    host.say(Event::Hello {
        protocol: PROTOCOL + 1,
        cef: String::new(),
        sandbox: true,
    })
    .await;
    rig.until_that("refused", || waiting(&rig, "protocol"))
        .await;
    assert_eq!(rig.web.status().starts, 2);
    assert_eq!(rig.ended.load(Ordering::Relaxed), 3);
}

/// Its first page can take the browser longer than a page that is there may be
/// silent: seen on Windows with a new profile (the sign-out, 25.12.2026).
#[tokio::test]
async fn a_new_host_may_be_silent_longer_until_its_first_page_came() {
    let mut rig = rig(&["https://a.sk/"], &[]).await;
    rig.load(0, Why::Live(9));
    let mut host = rig.host().await;
    host.hello().await;
    let (page, ..) = host.opened().await;
    sleep(SILENCE + Duration::from_secs(1)).await;
    host.say(Event::Committed { page }).await;
    host.say(Event::Loaded { page, status: 200 }).await;
    rig.until(0, READY).await;
    assert_eq!(rig.web.status().starts, 1);
}

#[tokio::test]
async fn cef_is_got_as_soon_as_an_item_is_a_page() {
    let rig = rig(&["https://a.sk/"], &[]).await;
    let got = || rig.got.load(Ordering::Relaxed) == 1;
    rig.until_that("got", got).await;
    let off = || rig.web.status().host == HostState::Off;
    rig.until_that("off again, no page is loaded", off).await;
}

/// The reason stays to be read, and a page that is wanted waits for no try
/// ahead; its own failed one is not repeated each time the host is started.
#[tokio::test]
async fn cef_that_could_not_be_got_ahead_is_got_for_the_page() {
    let failed = |why: &str| NoBundle::from(why.to_string());
    let no_cef = [failed("the disk is full"), failed("no internet")];
    let rig = rig_of(&["https://a.sk/"], &[], &no_cef, false).await;
    let waits = |why: &str| {
        let reason = why.to_string();
        rig.web.status().host == HostState::Waiting { reason }
    };
    rig.until_that("the reason", || waits("the disk is full"))
        .await;
    sleep(Duration::from_millis(100)).await;
    assert!(waits("the disk is full"), "it stays");
    assert_eq!(rig.got.load(Ordering::Relaxed), 1);
    rig.load(0, Why::Live(9));
    rig.until_that("the page's own", || waits("no internet"))
        .await;
    // The next start, 2 s later.
    sleep(Duration::from_millis(2_500)).await;
    assert!(waits("no internet"));
    assert_eq!(rig.got.load(Ordering::Relaxed), 2);
    let state = &rig.web.status().pages[0];
    assert!(state.reason.as_ref().unwrap().contains("no internet"));
}

/// The download can take minutes, and the person waits for an answer.
#[tokio::test]
async fn logins_are_deleted_while_cef_is_being_got() {
    let data = tempfile::tempdir().unwrap();
    let profile = data.path().join("web-profile");
    std::fs::create_dir(&profile).unwrap();
    let web = Arc::<WebHost>::default();
    let (hosts, _) = mpsc::unbounded_channel();
    let mut launch = FakeLaunch {
        profile: profile.clone(),
        web: web.clone(),
        said: Arc::default(),
        hosts,
        failing: Vec::new(),
        ended: Arc::default(),
        has_cef: false,
        got: Arc::default(),
        slow: true,
        no_cef: Vec::new(),
    };
    tokio::select! {
        _ = get_cef(&web, &mut launch) => panic!("it was got"),
        out = timeout(Duration::from_secs(10), web.sign_out()) => {
            assert_eq!(out.expect("an answer"), Ok(()));
        }
    }
    assert!(!profile.exists());
}

#[tokio::test]
async fn cef_is_not_got_ahead_while_background_jobs_are_held() {
    let mut rig = rig_of(&["https://a.sk/"], &[], &[], true).await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.got.load(Ordering::Relaxed), 0);
    assert_eq!(rig.web.status().host, HostState::Off);
    // A page on the program waits for no hold.
    rig.load(0, Why::Live(9));
    rig.host().await.hello().await;
    assert_eq!(rig.got.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn cef_is_looked_for_again_when_the_hold_is_over() {
    let rig = rig(&["https://a.sk/"], &[]).await;
    background_hold::hold_for_a_minute(&rig.pool).await;
    let (hosts, _) = mpsc::unbounded_channel();
    let mut launch = FakeLaunch {
        profile: PathBuf::new(),
        web: Arc::default(),
        said: Arc::default(),
        hosts,
        failing: Vec::new(),
        ended: Arc::default(),
        has_cef: false,
        got: Arc::default(),
        slow: false,
        no_cef: vec![NoBundle::WrongSum("another file".into())],
    };
    let (mut tries, none) = (Tries::default(), Tries::default());
    let web = WebHost::default();
    let got = |launch: &FakeLaunch| launch.got.load(Ordering::Relaxed);
    let before = Instant::now();
    let next = prepared(&web, &rig.pool, &mut launch, &mut tries, &none).await;
    assert!(next.unwrap() >= before + PAGE_ITEMS_EVERY);
    assert_eq!(got(&launch), 0);
    background_hold::end_hold(&rig.pool).await;
    // The wrong file: not again before the next start of SongPlayer.
    let next = prepared(&web, &rig.pool, &mut launch, &mut tries, &none).await;
    assert_eq!((next, got(&launch)), (None, 1));
    let reason = "another file".to_string();
    assert_eq!(idle(false, [&none, &tries]), HostState::Waiting { reason });
    assert_eq!(idle(true, [&none, &tries]), HostState::Off);
    // Nor after a page's own try, whichever failure it was.
    let (mut fresh, now) = (Tries::default(), Instant::now());
    let next = prepared(&web, &rig.pool, &mut launch, &mut fresh, &tries).await;
    assert_eq!((next, got(&launch)), (None, 1));
    let mut wanted = Tries::default();
    wanted.failed(&NoBundle::from("no internet".to_string()), now);
    let next = prepared(&web, &rig.pool, &mut launch, &mut fresh, &wanted).await;
    assert_eq!((next, got(&launch)), (wanted.again(), 1));
    launch.has_cef = true;
    let next = prepared(&web, &rig.pool, &mut launch, &mut tries, &none).await;
    assert_eq!((next, got(&launch)), (None, 1), "it is there");
}

#[tokio::test]
async fn without_a_page_no_cef_is_got() {
    let mut rig = rig(&[], &[]).await;
    assert!(stored::any(&rig.pool).await.is_ok_and(|any| !any));
    rig.end.send(()).unwrap();
    timeout(Duration::from_secs(30), &mut rig.task)
        .await
        .expect("the task ends")
        .unwrap();
    assert_eq!(rig.got.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn the_shutdown_lets_the_host_write_its_logins() {
    let mut rig = rig(&["https://a.sk/"], &[]).await;
    rig.load(0, Why::Live(9));
    let mut host = rig.host().await;
    host.hello().await;
    host.opened().await;
    rig.end.send(()).unwrap();
    assert_eq!(host.next().await, Command::Quit);
    assert!(!rig.task.is_finished(), "it waits for the host's end");
    drop(host);
    timeout(Duration::from_secs(30), rig.task)
        .await
        .expect("the task ends")
        .unwrap();
}

#[tokio::test]
async fn a_view_has_the_hand_until_it_ends() {
    let rig = rig(&["https://a.sk/", "https://b.sk/"], &[]).await;
    let [a, b] = [rig.pages[0].0, rig.pages[1].0];
    let hand = rig.web.take(a, &rig.pages[0].1, false).unwrap();
    assert!(rig.web.still_open(a) && !rig.web.still_open(b));
    assert!(rig.web.may_take(a) && !rig.web.may_take(b));
    drop(hand);
    assert!(!rig.web.may_take(b), "its line broke");
    let hand = rig.web.take(a, &rig.pages[0].1, false).unwrap();
    hand.given_back();
    assert!(!rig.web.may_take(b), "the rejoin time of before");
    let hand = rig.web.take(b, &rig.pages[1].1, true).unwrap();
    hand.given_back();
    assert!(rig.web.may_take(a));
}

#[test]
fn the_store_is_read_once_at_a_time_and_never_before_the_browser_runs() {
    let mut reading = false;
    assert!(!begins_read(false, &mut reading));
    assert!(!reading, "nothing began");
    assert!(begins_read(true, &mut reading));
    assert!(reading);
    assert!(!begins_read(true, &mut reading));
}

#[test]
fn the_rest_after_a_failed_host_is_in_real_time() {
    for (failures, ran) in [(0, 1), (3, 1), (3, 3600)] {
        let (count, wait) = after_host_end(failures, ran * 10_000_000);
        assert!(wait > 0);
        let got = rest_after(failures, Duration::from_secs(ran as u64));
        assert_eq!(got, (count, Duration::from_micros(wait as u64 / 10)));
    }
}
