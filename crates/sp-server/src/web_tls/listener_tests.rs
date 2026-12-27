//! The TLS listener over real sockets on 127.0.0.1, its certificate signed
//! by a test CA. Every wait is bounded.

use std::sync::Arc;

use axum::Router;
use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::routing::get;
use futures::{SinkExt as _, StreamExt as _};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::*;
use crate::dante_guard::{Cidr, DanteGuard, DanteRefusals, Side};
use crate::web_tls::cert::{Slot, store};
use crate::web_tls::test_certs::{TestCa, connect, handshake};

const NAME: &str = "sp.example.org";
const BOUND: Duration = Duration::from_secs(10);

fn router() -> Router {
    let echo = |upgrade: WebSocketUpgrade| async {
        upgrade.on_upgrade(|mut socket| async move {
            while let Some(Ok(message)) = socket.recv().await {
                if let Message::Text(text) = message {
                    let answer = Message::Text(format!("echo {text}").into());
                    socket.send(answer).await.unwrap();
                }
            }
        })
    };
    Router::new()
        .route("/", get(|| async { "ok" }))
        .route("/ws", get(echo))
}

/// Keeps what is stored in `dir`, once it is there to be served; with no
/// token nobody is asked for more.
async fn keep(dir: &tempfile::TempDir) -> wstack_https::Kept {
    let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
    let store = store(dir.path(), NAME);
    let kept = wstack_https::keep(
        NAME.into(),
        "test",
        "no token".into(),
        store,
        move |https| {
            let _ = tell.send(https.until);
        },
    );
    while told.recv().await.unwrap().is_none() {}
    kept
}

fn acceptor(slot: &Arc<Slot>) -> TlsAcceptor {
    TlsAcceptor::from(Arc::new(wstack_https::config(slot.clone()).unwrap()))
}

struct Server {
    addr: SocketAddr,
    ca: TestCa,
    slot: Arc<Slot>,
    dir: tempfile::TempDir,
    guard: Arc<DanteGuard>,
}

/// A server of [`router`] behind a guard refusing `refused`, with these
/// handshake bounds, serving a certificate of `ca`.
async fn server(refused: &[&str], limit: Duration, most: usize) -> Server {
    let ca = TestCa::make();
    let dir = tempfile::tempdir().unwrap();
    ca.stored(dir.path(), NAME, 90);
    let slot = Arc::new(Slot::default());
    slot.set(Some(keep(&dir).await));
    let nets = refused.iter().map(|s| Cidr::parse(s).unwrap()).collect();
    let guard = Arc::new(DanteGuard::new(nets));
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let listener = TlsListener::with_limits(
        GuardedListener::new(tcp, guard.clone(), Side::Https),
        acceptor(&slot),
        limit,
        most,
    );
    assert_eq!(listener.local_addr().unwrap(), addr);
    tokio::spawn(async move { axum::serve(listener, router()).await.unwrap() });
    Server {
        addr,
        ca,
        slot,
        dir,
        guard,
    }
}

/// The whole answer to a `GET /` over TLS.
async fn get_root(server: &Server) -> Result<String, String> {
    let exchange = async {
        let mut tls = connect(server.addr, NAME, &server.ca.pem).await?;
        tls.write_all(b"GET / HTTP/1.1\r\nHost: sp\r\nConnection: close\r\n\r\n")
            .await
            .map_err(|e| e.to_string())?;
        let mut answer = String::new();
        tls.read_to_string(&mut answer)
            .await
            .map_err(|e| e.to_string())?;
        Ok(answer)
    };
    tokio::time::timeout(BOUND, exchange)
        .await
        .expect("the server neither answered nor closed in time")
}

#[tokio::test]
async fn the_router_answers_over_tls() {
    let server = server(&[], HANDSHAKE_LIMIT, MAX_HANDSHAKES).await;
    let answer = get_root(&server).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with("ok"), "{answer}");
    assert_eq!(HANDSHAKE_LIMIT, Duration::from_secs(10));
    assert_eq!(MAX_HANDSHAKES, 64);
}

#[tokio::test]
async fn a_websocket_upgrades_through_the_tls_listener() {
    let server = server(&[], HANDSHAKE_LIMIT, MAX_HANDSHAKES).await;
    let tls = connect(server.addr, NAME, &server.ca.pem).await.unwrap();
    let (mut socket, answer) = tokio_tungstenite::client_async(format!("wss://{NAME}/ws"), tls)
        .await
        .unwrap();
    assert_eq!(answer.status(), 101);
    socket.send("hello".into()).await.unwrap();
    let echoed = tokio::time::timeout(BOUND, socket.next()).await.unwrap();
    assert_eq!(
        echoed.unwrap().unwrap().into_text().unwrap().as_str(),
        "echo hello"
    );
}

#[tokio::test]
async fn a_new_certificate_is_served_to_the_next_connection() {
    let server = server(&[], HANDSHAKE_LIMIT, MAX_HANDSHAKES).await;
    let first = handshake(server.addr, NAME, &server.ca.pem).await.unwrap();
    let open = connect(server.addr, NAME, &server.ca.pem).await.unwrap();
    // Another CA's certificate: only a client that trusts that CA can tell.
    let other = TestCa::make();
    let pair = other.stored(server.dir.path(), NAME, 60);
    server.slot.set(Some(keep(&server.dir).await));
    let second = handshake(server.addr, NAME, &other.pem).await.unwrap();
    assert_eq!(second, pair.der);
    assert_ne!(second, first);
    assert!(
        handshake(server.addr, NAME, &server.ca.pem).await.is_err(),
        "the old one is served no more"
    );
    // The connection open since before the swap still works.
    let mut open = open;
    open.write_all(b"GET / HTTP/1.1\r\nHost: sp\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut answer = String::new();
    open.read_to_string(&mut answer).await.unwrap();
    assert!(answer.ends_with("ok"), "{answer}");
}

#[tokio::test]
async fn before_the_first_certificate_a_handshake_is_refused_at_once() {
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let listener = TlsListener::new(
        GuardedListener::new(tcp, Arc::default(), Side::Https),
        acceptor(&Arc::default()),
    );
    tokio::spawn(async move { axum::serve(listener, router()).await.unwrap() });
    let ca = TestCa::make();
    let tried = tokio::time::timeout(Duration::from_secs(5), handshake(addr, NAME, &ca.pem));
    assert!(tried.await.expect("refused, not left hanging").is_err());
}

#[tokio::test]
async fn a_connection_on_the_dante_network_is_dropped_before_its_handshake() {
    let server = server(&["127.0.0.1/8"], HANDSHAKE_LIMIT, MAX_HANDSHAKES).await;
    assert!(get_root(&server).await.is_err());
    assert_eq!(server.guard.refusals(), DanteRefusals { http: 0, https: 1 });
    // The set changes live, as on `:8920`.
    server.guard.set_subnets(vec![]);
    assert!(get_root(&server).await.unwrap().ends_with("ok"));
    assert_eq!(server.guard.refusals(), DanteRefusals { http: 0, https: 1 });
}

#[tokio::test]
async fn a_stalled_or_failed_handshake_does_not_hold_up_the_next_client() {
    let server = server(&[], HANDSHAKE_LIMIT, MAX_HANDSHAKES).await;
    // Clients that connect and say nothing, and one that speaks plain HTTP.
    let mut silent = Vec::new();
    for _ in 0..5 {
        silent.push(TcpStream::connect(server.addr).await.unwrap());
    }
    let mut plain = TcpStream::connect(server.addr).await.unwrap();
    plain.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    let served = tokio::time::timeout(Duration::from_secs(5), get_root(&server));
    let answer = served.await.expect("well before the handshakes' limit");
    assert!(answer.unwrap().ends_with("ok"));
}

#[tokio::test]
async fn a_stalled_handshake_ends_at_its_limit_and_frees_its_place() {
    let limit = Duration::from_millis(300);
    let server = server(&[], limit, 2).await;
    let mut silent = Vec::new();
    for _ in 0..2 {
        silent.push(TcpStream::connect(server.addr).await.unwrap());
    }
    // Both places are taken: the next client waits until one is free again.
    assert!(get_root(&server).await.unwrap().ends_with("ok"));
    for mut client in silent {
        let mut rest = Vec::new();
        let closed = tokio::time::timeout(BOUND, client.read_to_end(&mut rest));
        let _ = closed.await.expect("closed by the server");
        assert!(rest.is_empty());
    }
}
