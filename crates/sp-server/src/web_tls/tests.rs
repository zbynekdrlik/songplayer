//! The node's HTTPS as a whole: the settings in a real database, the listener
//! over real sockets, the certificate out of a real store. Nobody outside is
//! ever asked: a token stands only beside a certificate that is not due (the
//! rig's `keep` checks it). Which certificate is served is proven by a TLS
//! handshake with a client that trusts one CA only.

use std::sync::Mutex;

use axum::routing::get;
use sp_core::web_tls::{WebTlsState, WebTlsStatus};
use tokio::net::TcpListener;
use wstack_https::Token;

use super::test_certs::{TestCa, connect, free_addr, handshake};
use super::*;
use crate::dante_guard::GuardedListener;
use crate::db::models::set_setting;
use crate::exit_wait::wait_ended;

const NAME: &str = "sp.example.org";
const OTHER: &str = "other.example.org";

/// The token each `keep` found in its store.
type Kepts = Arc<Mutex<Vec<Option<Token>>>>;

struct Rig {
    pool: SqlitePool,
    dir: tempfile::TempDir,
    state: Arc<WebTls>,
    kepts: Kepts,
    shutdown: broadcast::Sender<()>,
    task: Option<JoinHandle<()>>,
    node: Option<Node>,
}

fn router() -> Router {
    Router::new().route("/", get(|| async { "ok" }))
}

/// A node on `addr`, its settings empty, not started.
async fn rig(addr: &str) -> Rig {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let state = Arc::new(WebTls::default());
    let kepts = Kepts::default();
    let seen = kepts.clone();
    let node = Node {
        pool: pool.clone(),
        data_dir: dir.path().to_path_buf(),
        router: router(),
        guard: Arc::default(),
        state: state.clone(),
        addr: addr.parse().unwrap(),
        settings_every: Duration::from_millis(20),
        keep: Arc::new(move |name, store, tell| {
            let found = store.token().unwrap();
            assert!(
                found.is_none() || store.certificate(name).unwrap().is_some(),
                "this would ask Let's Encrypt"
            );
            seen.lock().unwrap().push(found);
            wstack_https::keep(name.into(), "test", state::NO_TOKEN.into(), store, tell)
        }),
    };
    Rig {
        pool,
        dir,
        state,
        kepts,
        shutdown: broadcast::channel(1).0,
        task: None,
        node: Some(node),
    }
}

impl Rig {
    async fn set(&self, key: &str, value: &str) {
        set_setting(&self.pool, key, value).await.unwrap();
    }

    fn start(&mut self) {
        let node = self.node.take().unwrap();
        self.task = Some(tokio::spawn(run(node, self.shutdown.subscribe())));
    }

    async fn until(&self, what: &str, holds: impl Fn(&WebTlsStatus) -> bool) -> WebTlsStatus {
        for _ in 0..1000 {
            let status = self.state.status();
            if holds(&status) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never {what}: {:?}", self.state.status());
    }

    async fn until_state(&self, state: WebTlsState) -> WebTlsStatus {
        self.until("in that state", |s| s.state == state).await
    }

    /// The tokens of the `keep`s so far, once there are `count`.
    async fn kept(&self, count: usize) -> Vec<Option<Token>> {
        for _ in 0..1000 {
            let kepts = self.kepts.lock().unwrap().clone();
            if kepts.len() >= count {
                return kepts;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never {count} times kept");
    }

    fn addr(&self) -> SocketAddr {
        self.state.bound_addr().expect("listening")
    }

    /// The app's exit: the shutdown, then its own wait for the task.
    async fn end(mut self) {
        self.shutdown.send(()).unwrap();
        let task = self.task.take().unwrap();
        assert!(
            wait_ended("https", task, EXIT_WAIT).await,
            "it ends in time"
        );
    }
}

/// What is presented for `name` once the certificate is there: a `keep` that
/// just began reads it from the disk first.
async fn presented(addr: SocketAddr, name: &str, ca: &TestCa) -> Vec<u8> {
    for _ in 0..1000 {
        if let Ok(der) = handshake(addr, name, &ca.pem).await {
            return der;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never served");
}

/// Whether nobody listens at `addr`, now or a moment later: what runs in the
/// port ends by itself after it was dropped.
async fn refused(addr: SocketAddr) -> bool {
    for _ in 0..50 {
        if tokio::net::TcpStream::connect(addr).await.is_err() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

#[tokio::test]
async fn without_a_name_nothing_is_bound_and_nothing_is_kept() {
    let mut rig = rig(&free_addr().to_string()).await;
    rig.set(SETTING_ACME_CF_TOKEN, &"t".repeat(24)).await;
    // A name written past the checked PATCH counts as none.
    rig.set(SETTING_WEB_TLS_NAME, "../evil.example.org").await;
    rig.start();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.state.status(), WebTlsStatus::default());
    assert_eq!(rig.state.bound_addr(), None);
    assert!(rig.kepts.lock().unwrap().is_empty());
    assert!(!rig.dir.path().join("tls").exists());
    rig.end().await;
}

#[tokio::test]
async fn a_name_set_while_running_is_served_and_a_cleared_one_closes_the_port() {
    let mut rig = rig(&free_addr().to_string()).await;
    let ca = TestCa::make();
    let pair = ca.stored(rig.dir.path(), NAME, 90);
    rig.start();
    tokio::time::sleep(Duration::from_millis(60)).await;
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    let status = rig.until_state(WebTlsState::Serving).await;
    assert_eq!(status.name.as_deref(), Some(NAME));
    assert!(status.listening);
    assert_eq!(status.not_after, Some(pair.not_after));
    let addr = rig.addr();
    assert_eq!(presented(addr, NAME, &ca).await, pair.der);

    rig.set(SETTING_WEB_TLS_NAME, "").await;
    rig.until("closed", |s| !s.listening).await;
    let status = rig.until_state(WebTlsState::Off).await;
    assert_eq!(status, WebTlsStatus::default());
    assert!(refused(addr).await);
    // Back again.
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.until_state(WebTlsState::Serving).await;
    let served = presented(rig.addr(), NAME, &ca).await;
    assert_eq!(served, pair.der);
    rig.end().await;
}

#[tokio::test]
async fn a_changed_token_is_used_at_once_on_the_same_open_port() {
    let mut rig = rig(&free_addr().to_string()).await;
    let ca = TestCa::make();
    ca.stored(rig.dir.path(), NAME, 90);
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.start();
    rig.until_state(WebTlsState::Serving).await;
    let addr = rig.addr();
    assert_eq!(rig.kept(1).await, [None]);
    let (first, second) = ("a".repeat(24), "b".repeat(24));
    rig.set(SETTING_ACME_CF_TOKEN, &first).await;
    rig.kept(2).await;
    // The same token read again and again changes nothing.
    tokio::time::sleep(Duration::from_millis(300)).await;
    rig.set(SETTING_ACME_CF_TOKEN, &second).await;
    rig.kept(3).await;
    rig.set(SETTING_ACME_CF_TOKEN, "").await;
    let parsed = |text: &str| Some(Token::parse(text).unwrap());
    let expected = [None, parsed(&first), parsed(&second), None];
    assert_eq!(rig.kept(4).await, expected);
    rig.until_state(WebTlsState::Serving).await;
    assert_eq!(rig.addr(), addr);
    presented(addr, NAME, &ca).await;
    rig.end().await;
}

#[tokio::test]
async fn without_a_token_it_says_so_and_refuses_a_handshake_at_once() {
    let mut rig = rig(&free_addr().to_string()).await;
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.start();
    let status = rig
        .until("without a token", |s| {
            s.state == WebTlsState::NoToken && s.listening
        })
        .await;
    assert_eq!(status.last_error.as_deref(), Some(state::NO_TOKEN));
    let ca = TestCa::make();
    let tried = handshake(rig.addr(), NAME, &ca.pem);
    let tried = tokio::time::timeout(Duration::from_secs(5), tried).await;
    assert!(tried.expect("not left hanging").is_err());
    rig.end().await;
}

/// The certificate SongPlayer 1.1 and older stored is served by the first
/// start after it, with the same end: none is asked for.
#[tokio::test]
async fn the_certificate_of_an_older_songplayer_is_served() {
    let mut rig = rig(&free_addr().to_string()).await;
    let ca = TestCa::make();
    let pair = ca.pair(NAME, 80);
    let folder = rig.dir.path().join("tls").join(NAME);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("certificate.pem"), &pair.text).unwrap();
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.set(SETTING_ACME_CF_TOKEN, &"t".repeat(24)).await;
    rig.start();
    let status = rig.until_state(WebTlsState::Serving).await;
    assert_eq!(status.not_after, Some(pair.not_after));
    assert_eq!(status.last_error, None);
    let served = presented(rig.addr(), NAME, &ca).await;
    assert_eq!(served, pair.der);
    assert!(!folder.join("certificate.pem").exists());
    rig.end().await;
}

/// While the older certificate is good but cannot be stored, nothing is asked
/// for in its place: it waits on the disk, the status says why, and it is
/// tried again without a restart.
#[tokio::test]
async fn an_older_certificate_that_cannot_be_stored_yet_is_waited_for() {
    let mut rig = rig(&free_addr().to_string()).await;
    let ca = TestCa::make();
    let pair = ca.pair(NAME, 80);
    let folder = rig.dir.path().join("tls").join(NAME);
    // A folder in the file's place: it cannot be written.
    let blocked = folder.join("certificate.sealed");
    std::fs::create_dir_all(blocked.join("x")).unwrap();
    std::fs::write(folder.join("certificate.pem"), &pair.text).unwrap();
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.set(SETTING_ACME_CF_TOKEN, &"t".repeat(24)).await;
    rig.start();
    let status = rig.until("told why", |s| s.last_error.is_some()).await;
    let error = status.last_error.unwrap();
    assert!(error.contains("certificate.sealed"), "{error}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(rig.kepts.lock().unwrap().is_empty(), "nothing is asked for");
    assert!(folder.join("certificate.pem").exists());
    std::fs::remove_dir_all(&blocked).unwrap();
    let status = rig.until_state(WebTlsState::Serving).await;
    assert_eq!(status.not_after, Some(pair.not_after));
    assert_eq!(presented(rig.addr(), NAME, &ca).await, pair.der);
    rig.end().await;
}

/// An older certificate that can never be used holds nothing up.
#[tokio::test]
async fn an_older_certificate_that_cannot_be_used_is_not_waited_for() {
    let foreign = TestCa::make().pair(OTHER, 80).text;
    for older in [foreign.as_bytes(), b"damaged \xff\xfe"] {
        let mut rig = rig(&free_addr().to_string()).await;
        let folder = rig.dir.path().join("tls").join(NAME);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("certificate.pem"), older).unwrap();
        rig.set(SETTING_WEB_TLS_NAME, NAME).await;
        rig.start();
        assert_eq!(rig.kept(1).await, [None]);
        rig.until_state(WebTlsState::NoToken).await;
        rig.end().await;
    }
}

/// What is stored is served, also when the older file cannot be deleted.
#[cfg(unix)]
#[tokio::test]
async fn an_older_certificate_that_cannot_be_deleted_holds_nothing_up() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut rig = rig(&free_addr().to_string()).await;
    let ca = TestCa::make();
    let folder = rig.dir.path().join("tls").join(NAME);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("certificate.pem"), &ca.pair(NAME, 20).text).unwrap();
    let old = std::fs::File::options()
        .write(true)
        .open(folder.join("certificate.pem"));
    let before = std::time::SystemTime::now() - Duration::from_secs(900);
    old.unwrap().set_modified(before).unwrap();
    let pair = ca.stored(rig.dir.path(), NAME, 80);
    let may = |mode| {
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    may(0o500);
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.start();
    let status = rig.until_state(WebTlsState::Serving).await;
    assert_eq!(status.not_after, Some(pair.not_after));
    assert_eq!(presented(rig.addr(), NAME, &ca).await, pair.der);
    may(0o700);
    rig.end().await;
}

#[test]
fn a_reason_is_logged_once_and_a_new_one_again() {
    let cap = crate::test_log::Captured::default();
    let _log = tracing::subscriber::set_default(crate::test_log::capturing(&cap));
    let mut told = None;
    for why in ["disk full", "disk full", "denied"] {
        tell_once(&mut told, why.into());
    }
    assert_eq!(told.as_deref(), Some("denied"));
    assert_eq!(cap.lines_with("https: disk full").len(), 1);
    assert_eq!(cap.lines_with("https: denied").len(), 1);
}

/// The exit waits for a request that is being answered.
#[tokio::test]
async fn an_open_request_is_answered_before_the_end() {
    use tokio::io::AsyncWriteExt as _;
    let mut rig = rig(&free_addr().to_string()).await;
    let ca = TestCa::make();
    ca.stored(rig.dir.path(), NAME, 90);
    let (asked, answered) = (watch::channel(false).0, watch::channel(false).0);
    let (began, ended) = (asked.clone(), answered.clone());
    let slow = move || async move {
        began.send_replace(true);
        tokio::time::sleep(Duration::from_millis(400)).await;
        ended.send_replace(true);
        "ok"
    };
    rig.node.as_mut().unwrap().router = Router::new().route("/", get(slow));
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.start();
    rig.until_state(WebTlsState::Serving).await;
    presented(rig.addr(), NAME, &ca).await;
    let mut open = connect(rig.addr(), NAME, &ca.pem).await.unwrap();
    let request = "GET / HTTP/1.1\r\nHost: sp\r\nConnection: close\r\n\r\n";
    open.write_all(request.as_bytes()).await.unwrap();
    asked.subscribe().wait_for(|asked| *asked).await.unwrap();
    rig.end().await;
    assert!(*answered.borrow());
}

#[tokio::test]
async fn a_token_that_cannot_be_stored_is_tried_again() {
    let mut rig = rig(&free_addr().to_string()).await;
    TestCa::make().stored(rig.dir.path(), NAME, 90);
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.start();
    rig.kept(1).await;
    let blocked = rig.dir.path().join("tls").join("cloudflare-token.sealed");
    std::fs::create_dir_all(blocked.join("x")).unwrap();
    let token = "a".repeat(24);
    rig.set(SETTING_ACME_CF_TOKEN, &token).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rig.kept(1).await, [None], "kept as before meanwhile");
    std::fs::remove_dir_all(&blocked).unwrap();
    let expected = [None, Some(Token::parse(&token).unwrap())];
    assert_eq!(rig.kept(2).await, expected);
    rig.end().await;
}

/// A cleared token leaves the disk also when no name is set any more.
#[tokio::test]
async fn a_token_cleared_after_the_name_is_taken_off_the_disk() {
    let mut rig = rig(&free_addr().to_string()).await;
    TestCa::make().stored(rig.dir.path(), NAME, 90);
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.set(SETTING_ACME_CF_TOKEN, &"a".repeat(24)).await;
    rig.start();
    rig.until_state(WebTlsState::Serving).await;
    let file = rig.dir.path().join("tls").join("cloudflare-token.sealed");
    assert!(file.exists());
    rig.set(SETTING_WEB_TLS_NAME, "").await;
    rig.until_state(WebTlsState::Off).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(file.exists(), "a cleared name alone keeps the token");
    rig.set(SETTING_ACME_CF_TOKEN, "").await;
    for _ in 0..500 {
        if !file.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!file.exists());
    rig.end().await;
}

#[tokio::test]
async fn a_due_certificate_is_served_with_the_reason_it_is_not_renewed() {
    let mut rig = rig(&free_addr().to_string()).await;
    let ca = TestCa::make();
    let pair = ca.stored(rig.dir.path(), NAME, 10);
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.start();
    let status = rig.until_state(WebTlsState::ServingRenewalFailed).await;
    assert_eq!(status.not_after, Some(pair.not_after));
    assert_eq!(status.last_error.as_deref(), Some(state::NO_TOKEN));
    let served = presented(rig.addr(), NAME, &ca).await;
    assert_eq!(served, pair.der);
    rig.end().await;
}

#[tokio::test]
async fn another_name_has_a_certificate_of_its_own() {
    let mut rig = rig(&free_addr().to_string()).await;
    let ca = TestCa::make();
    let first = ca.stored(rig.dir.path(), NAME, 90);
    let second = ca.stored(rig.dir.path(), OTHER, 80);
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.start();
    rig.until_state(WebTlsState::Serving).await;
    let served = presented(rig.addr(), NAME, &ca).await;
    assert_eq!(served, first.der);
    rig.set(SETTING_WEB_TLS_NAME, OTHER).await;
    let status = rig
        .until("the other name served", |s| {
            s.name.as_deref() == Some(OTHER) && s.state == WebTlsState::Serving
        })
        .await;
    assert_eq!(status.not_after, Some(second.not_after));
    let served = presented(rig.addr(), OTHER, &ca).await;
    assert_eq!(served, second.der);
    rig.end().await;
}

#[tokio::test]
async fn a_taken_port_costs_https_only_and_is_tried_again() {
    let holder = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken = holder.local_addr().unwrap();
    let mut rig = rig(&taken.to_string()).await;
    TestCa::make().stored(rig.dir.path(), NAME, 90);
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    // The plain listener, as `lib.rs` serves it beside this one.
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let plain = tcp.local_addr().unwrap();
    let listener = GuardedListener::new(tcp, Arc::default(), Side::Http);
    tokio::spawn(async move { axum::serve(listener, router()).await.unwrap() });
    rig.start();
    let status = rig
        .until("refused the port", |s| s.last_error.is_some())
        .await;
    assert_eq!(status.state, WebTlsState::Waiting);
    assert!(!status.listening);
    let error = status.last_error.unwrap();
    let expected = format!("port {} cannot be opened: ", taken.port());
    assert!(error.starts_with(&expected), "{error}");
    let answer = reqwest::get(format!("http://{plain}/")).await.unwrap();
    assert_eq!(answer.text().await.unwrap(), "ok", ":8920 still serves");
    // Free again: opened at the next try.
    drop(holder);
    let status = rig.until_state(WebTlsState::Serving).await;
    assert_eq!(status.last_error, None);
    assert_eq!(rig.addr(), taken);
    rig.end().await;
}

#[tokio::test]
async fn an_unreadable_database_changes_nothing_and_the_shutdown_closes_the_port() {
    let mut rig = rig(&free_addr().to_string()).await;
    let ca = TestCa::make();
    ca.stored(rig.dir.path(), NAME, 90);
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.start();
    rig.until_state(WebTlsState::Serving).await;
    rig.pool.close().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let addr = rig.addr();
    // A connection that stays open does not hold up the shutdown.
    let open = connect(addr, NAME, &ca.pem).await.unwrap();
    rig.end().await;
    assert!(refused(addr).await);
    drop(open);
}

/// The wait itself is `exit_wait`'s.
#[test]
fn the_exit_waits_longer_than_the_task_s_own_wait() {
    assert!(DRAIN_WAIT < EXIT_WAIT && EXIT_WAIT <= Duration::from_secs(6));
}

/// Children inherit what is inheritable: an inheritable listening socket would
/// stay open in a running yt-dlp after the name was cleared or SongPlayer was
/// killed. (On Windows tokio's own bind makes one; on Unix none does.)
#[tokio::test]
async fn a_running_child_process_does_not_keep_the_port_open() {
    let addr = free_addr();
    let (told, mut open) = watch::channel(false);
    let tell = move |why: Option<String>| {
        told.send_replace(why.is_none());
    };
    let listener = Shared::open(addr, vec![NAME.into()], |_, _| true, tell);
    open.wait_for(|open| *open).await.unwrap();
    let (program, args): (&str, &[&str]) = if cfg!(windows) {
        ("ping", &["-n", "60", "127.0.0.1"])
    } else {
        ("sleep", &["60"])
    };
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    assert!(!refused(addr).await, "open while it is held here");
    drop(listener);
    let closed = refused(addr).await;
    let running = child.try_wait().unwrap().is_none();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(running, "the child lived through the check");
    assert!(closed, "the child holds the port open");
}
