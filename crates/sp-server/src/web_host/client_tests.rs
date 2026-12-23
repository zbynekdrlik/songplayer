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
struct Host {
    reader: ReadHalf<DuplexStream>,
    writer: WriteHalf<DuplexStream>,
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

    async fn next(&mut self) -> Command {
        let next = read_command(&mut self.reader);
        timeout(Duration::from_secs(60), next)
            .await
            .expect("a command")
            .unwrap()
    }

    async fn say(&mut self, event: Event) {
        write(&mut self.writer, &event.frame().unwrap())
            .await
            .unwrap();
    }

    /// The start until the browser runs.
    async fn hello(&mut self) {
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
        assert_eq!(profile_dir, std::path::Path::new("/profile"));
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

    async fn opened(&mut self) -> (Page, String, View) {
        match self.next().await {
            Command::Open { page, url, view } => (page, url, view),
            other => panic!("{other:?}"),
        }
    }
}

struct FakeLaunch(
    mpsc::UnboundedSender<Host>,
    Vec<String>,
    Arc<AtomicU64>,
    Arc<AtomicU64>,
);

#[async_trait::async_trait]
impl Launch for FakeLaunch {
    type Reader = ReadHalf<DuplexStream>;
    type Writer = WriteHalf<DuplexStream>;
    type Process = FakeProcess;

    fn setup(&self) -> Setup {
        Setup {
            profile: "/profile".into(),
            logs: "/logs".into(),
            gpu: Gpu::Warp,
        }
    }

    async fn prepare(&mut self) -> Result<(), String> {
        self.3.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn start(&mut self) -> Result<Started<Self::Reader, Self::Writer, FakeProcess>, String> {
        if let Some(why) = self.1.pop() {
            return Err(why);
        }
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (reader, writer) = tokio::io::split(theirs);
        let _ = self.0.send(Host {
            reader,
            writer,
            proxy: 0,
        });
        let (reader, writer) = tokio::io::split(ours);
        Ok(Started {
            reader,
            writer,
            process: FakeProcess(self.2.clone()),
        })
    }
}

struct Rig {
    web: Arc<WebHost>,
    pool: SqlitePool,
    hosts: mpsc::UnboundedReceiver<Host>,
    end: broadcast::Sender<()>,
    task: tokio::task::JoinHandle<()>,
    pages: Vec<(i64, WebPage)>,
    ended: Arc<AtomicU64>,
    prepared: Arc<AtomicU64>,
}

/// SongPlayer with the pages `urls` in its store; `failing` starts fail
/// first. The client runs on the real clock of a test that never waits long.
async fn rig(urls: &[&str], failing: &[&str]) -> Rig {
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
    let web = Arc::<WebHost>::default();
    let (tell, hosts) = mpsc::unbounded_channel();
    let (end, shutdown) = broadcast::channel(1);
    let failing = failing.iter().rev().map(ToString::to_string).collect();
    let ended = Arc::<AtomicU64>::default();
    let prepared = Arc::<AtomicU64>::default();
    let launch = FakeLaunch(tell, failing, ended.clone(), prepared.clone());
    let task = tokio::spawn(run(web.clone(), pool.clone(), &Net, launch, shutdown));
    Rig {
        web,
        pool,
        hosts,
        end,
        task,
        pages,
        ended,
        prepared,
    }
}

impl Rig {
    fn load(&self, n: usize, why: Why) -> Arc<Feed> {
        let (id, page) = &self.pages[n];
        self.web.load(*id, page, why).unwrap()
    }

    async fn host(&mut self) -> Host {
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
    async fn until(&self, n: usize, state: State) {
        self.until_that(&format!("{state:?}"), || self.state(n) == Some(state))
            .await;
    }

    async fn until_that(&self, what: &str, f: impl Fn() -> bool) {
        for _ in 0..3_000 {
            if f() {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("not {what}: {:?}", self.web.status().host);
    }
}

const READY: State = State::Ready { http_status: 200 };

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
    let input = Input::Click { x: 3, y: 4 };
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

#[tokio::test]
async fn cef_is_got_as_soon_as_an_item_is_a_page() {
    let rig = rig(&["https://a.sk/"], &[]).await;
    let got = || rig.prepared.load(Ordering::Relaxed) == 1;
    rig.until_that("prepared", got).await;
    let off = || rig.web.status().host == HostState::Off;
    rig.until_that("off again, no page is loaded", off).await;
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
    assert_eq!(rig.prepared.load(Ordering::Relaxed), 0);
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
