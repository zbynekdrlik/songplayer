//! The node's HTTPS as a whole: the settings in a real database, the two
//! listeners over real sockets, the certificate from the ACME and Cloudflare
//! doubles. Which certificate is served is proven by a TLS handshake with a
//! client that trusts one CA only.

use axum::routing::get;
use sp_core::web_tls::{WebTlsState, WebTlsStatus};

use super::acme::double::SharedCa;
use super::acme::tests::{cf_token, doubles};
use super::cloudflare::double::Shared as CfApi;
use super::test_certs::{DAY, TestCa, connect, handshake, now};
use super::*;
use crate::db::models::set_setting;

const NAME: &str = "sp.example.org";
const OTHER: &str = "other.example.org";

struct Rig {
    pool: SqlitePool,
    dir: tempfile::TempDir,
    state: Arc<WebTls>,
    cf_api: CfApi,
    ca: SharedCa,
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
    let (pattern, cf_api, ca) = doubles(dir.path(), NAME).await;
    let state = Arc::new(WebTls::default());
    let (directory, api) = (pattern.directory.clone(), pattern.cloudflare_api.clone());
    let node = Node {
        pool: pool.clone(),
        data_dir: dir.path().to_path_buf(),
        router: router(),
        guard: Arc::default(),
        state: state.clone(),
        addr: addr.parse().unwrap(),
        settings_every: Duration::from_millis(20),
        bind_retry: Duration::from_millis(50),
        acme: Box::new(move |name, store| Acme {
            directory: directory.clone(),
            cloudflare_api: api.clone(),
            propagation: Duration::ZERO,
            retry: pattern.retry,
            ..Acme::new(name, store, http::HttpClient::new())
        }),
    };
    Rig {
        pool,
        dir,
        state,
        cf_api,
        ca,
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

    fn addr(&self) -> SocketAddr {
        self.state.bound_addr().expect("listening")
    }

    fn ca_pem(&self) -> String {
        self.ca.lock().unwrap().test_ca.pem.clone()
    }

    /// The app's exit: the shutdown, then its own wait for the task.
    async fn end(mut self) {
        self.shutdown.send(()).unwrap();
        let task = self.task.take().unwrap();
        assert!(wait_ended(task, EXIT_WAIT).await, "it ends in time");
    }
}

async fn refused(addr: SocketAddr) -> bool {
    tokio::net::TcpStream::connect(addr).await.is_err()
}

#[tokio::test]
async fn without_a_name_nothing_is_bound_and_nobody_is_asked() {
    let mut rig = rig("127.0.0.1:0").await;
    rig.set(SETTING_ACME_CF_TOKEN, &cf_token()).await;
    // A name written past the checked PATCH counts as none.
    rig.set(SETTING_WEB_TLS_NAME, "../evil.example.org").await;
    rig.start();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.state.status(), WebTlsStatus::default());
    assert_eq!(rig.state.bound_addr(), None);
    assert!(rig.cf_api.lock().unwrap().calls.is_empty());
    assert!(rig.ca.lock().unwrap().requests.is_empty());
    assert!(!rig.dir.path().join("tls").exists());
    rig.end().await;
}

#[tokio::test]
async fn a_name_set_while_running_is_served_and_a_cleared_one_closes_the_port() {
    let mut rig = rig("127.0.0.1:0").await;
    rig.set(SETTING_ACME_CF_TOKEN, &cf_token()).await;
    rig.start();
    tokio::time::sleep(Duration::from_millis(60)).await;
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    let status = rig.until_state(WebTlsState::Serving).await;
    assert_eq!(status.name.as_deref(), Some(NAME));
    assert!(status.listening);
    let (addr, ca_pem) = (rig.addr(), rig.ca_pem());
    let served = handshake(addr, NAME, &ca_pem).await.unwrap();
    assert_eq!(Some(served.not_after), status.not_after);
    let stored = CertStore::new(rig.dir.path(), NAME).load(NAME).await;
    assert_eq!(
        stored.unwrap().unwrap().info,
        served,
        "kept for the next start"
    );

    rig.set(SETTING_WEB_TLS_NAME, "").await;
    rig.until("closed", |s| !s.listening).await;
    let status = rig.until_state(WebTlsState::Off).await;
    assert_eq!(status, WebTlsStatus::default());
    assert!(refused(addr).await);
    // Back again: the stored certificate, with no new order.
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.until_state(WebTlsState::Serving).await;
    assert_eq!(handshake(rig.addr(), NAME, &ca_pem).await.unwrap(), served);
    let requests = rig.ca.lock().unwrap().requests.clone();
    let orders = requests.iter().filter(|r| *r == "POST /new-order").count();
    assert_eq!(orders, 1);
    rig.end().await;
}

#[tokio::test]
async fn a_token_set_while_running_is_used_at_once() {
    let mut rig = rig("127.0.0.1:0").await;
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.start();
    let status = rig.until_state(WebTlsState::NoToken).await;
    let wait = status.next_attempt.unwrap() - now();
    assert!((290..=300).contains(&wait), "{wait}");
    assert!(rig.cf_api.lock().unwrap().calls.is_empty());
    // A wrong one fails; the right one is then tried at once too, not after
    // the failure's minute.
    rig.set(SETTING_ACME_CF_TOKEN, &"w".repeat(24)).await;
    let status = rig
        .until("refused", |s| {
            s.last_error.as_deref().is_some_and(|e| e.contains("403"))
        })
        .await;
    assert_eq!(status.state, WebTlsState::Waiting);
    assert!(
        !status.last_error.unwrap().contains(&"w".repeat(24)),
        "never the token"
    );
    // The same token read again and again wakes nobody: one attempt, then
    // its minute.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.cf_api.lock().unwrap().calls.len(), 1);
    rig.set(SETTING_ACME_CF_TOKEN, &cf_token()).await;
    rig.until_state(WebTlsState::Serving).await;
    handshake(rig.addr(), NAME, &rig.ca_pem()).await.unwrap();
    rig.end().await;
}

#[tokio::test]
async fn a_failed_renewal_keeps_the_old_certificate_serving_until_one_works() {
    let mut rig = rig("127.0.0.1:0").await;
    // The stored certificate, of a CA of its own, has 10 days left.
    let old_ca = TestCa::make();
    let old = old_ca.pair(NAME, 10);
    let store = CertStore::new(rig.dir.path(), NAME);
    store.save(&old).await.unwrap();
    rig.ca.lock().unwrap().refuse_challenges = true;
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.set(SETTING_ACME_CF_TOKEN, &cf_token()).await;
    rig.start();
    let status = rig.until_state(WebTlsState::ServingRenewalFailed).await;
    assert_eq!(status.not_after, Some(old.info.not_after));
    let error = status.last_error.unwrap();
    assert!(error.starts_with("ACME challenge: "), "{error}");
    let served = handshake(rig.addr(), NAME, &old_ca.pem).await.unwrap();
    assert_eq!(served, old.info);
    assert_eq!(store.load(NAME).await.unwrap(), Some(old));
    assert!(rig.cf_api.lock().unwrap().records.is_empty());

    // The next attempt works (a token stored again wakes it): the new
    // certificate is served on the same open port, with no restart.
    let addr = rig.addr();
    rig.ca.lock().unwrap().refuse_challenges = false;
    let other_token = "d".repeat(24);
    rig.cf_api.lock().unwrap().token = other_token.clone();
    rig.set(SETTING_ACME_CF_TOKEN, &other_token).await;
    rig.until_state(WebTlsState::Serving).await;
    assert_eq!(rig.addr(), addr);
    let served = handshake(addr, NAME, &rig.ca_pem()).await.unwrap();
    assert!(served.not_after > now() + 80 * DAY, "{served:?}");
    assert!(handshake(addr, NAME, &old_ca.pem).await.is_err());
    rig.end().await;
}

#[tokio::test]
async fn another_name_gets_a_certificate_of_its_own() {
    let mut rig = rig("127.0.0.1:0").await;
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.set(SETTING_ACME_CF_TOKEN, &cf_token()).await;
    rig.start();
    rig.until_state(WebTlsState::Serving).await;
    rig.set(SETTING_WEB_TLS_NAME, OTHER).await;
    rig.until("the other name served", |s| {
        s.name.as_deref() == Some(OTHER) && s.state == WebTlsState::Serving
    })
    .await;
    let served = handshake(rig.addr(), OTHER, &rig.ca_pem()).await.unwrap();
    assert_eq!(served.names, vec![OTHER]);
    for name in [NAME, OTHER] {
        let store = CertStore::new(rig.dir.path(), name);
        let stored = store.load(name).await.unwrap().unwrap();
        assert_eq!(stored.info.names, vec![name]);
    }
    rig.end().await;
}

#[tokio::test]
async fn a_taken_port_costs_https_only_and_is_tried_again() {
    let holder = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken = holder.local_addr().unwrap();
    let mut rig = rig(&taken.to_string()).await;
    CertStore::new(rig.dir.path(), NAME)
        .save(&TestCa::make().pair(NAME, 90))
        .await
        .unwrap();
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
    let mut rig = rig("127.0.0.1:0").await;
    let ca = TestCa::make();
    CertStore::new(rig.dir.path(), NAME)
        .save(&ca.pair(NAME, 90))
        .await
        .unwrap();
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

/// The app's exit in the middle of an attempt: its challenge record is gone
/// from the DNS before the process ends.
#[tokio::test]
async fn the_exit_waits_until_the_challenge_record_is_gone() {
    let mut rig = rig("127.0.0.1:0").await;
    rig.ca.lock().unwrap().hang_at = Some("chall");
    rig.set(SETTING_WEB_TLS_NAME, NAME).await;
    rig.set(SETTING_ACME_CF_TOKEN, &cf_token()).await;
    rig.start();
    let cf_api = rig.cf_api.clone();
    for _ in 0..1000 {
        if cf_api.lock().unwrap().records.len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(cf_api.lock().unwrap().records.len(), 1, "written");
    rig.end().await;
    assert!(cf_api.lock().unwrap().records.is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_exit_never_waits_longer_than_its_bound() {
    let longest = CLEAN_UP_WAIT.max(DRAIN_WAIT);
    assert!(longest < EXIT_WAIT && EXIT_WAIT <= Duration::from_secs(6));
    let from = tokio::time::Instant::now();
    let stuck = tokio::spawn(std::future::pending::<()>());
    assert!(!wait_ended(stuck, EXIT_WAIT).await);
    assert_eq!(from.elapsed().as_secs(), EXIT_WAIT.as_secs());
    assert!(wait_ended(tokio::spawn(async {}), EXIT_WAIT).await);
}

/// Children inherit what is inheritable: an inheritable listening socket would
/// stay open in a running yt-dlp after the name was cleared or SongPlayer was
/// killed. (On Windows tokio's own bind makes one; on Unix none does.)
#[tokio::test]
async fn a_running_child_process_does_not_keep_the_port_open() {
    let listener = open("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = listener.local_addr().unwrap();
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
