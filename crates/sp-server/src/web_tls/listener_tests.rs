//! The TLS listener over real sockets on 127.0.0.1, its certificate signed
//! by a test CA. Every wait is bounded.

use std::sync::Arc;

use axum::Router;
use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::routing::get;
use futures::{SinkExt as _, StreamExt as _};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use super::*;
use crate::dante_guard::{Cidr, DanteRefusals};
use crate::web_tls::cert::{Slot, store};
use crate::web_tls::test_certs::{TestCa, connect, free_addr, handshake};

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
    keep_of(dir, NAME).await
}

async fn keep_of(dir: &tempfile::TempDir, name: &str) -> wstack_https::Kept {
    let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
    let store = store(dir.path(), name);
    let kept = wstack_https::keep(
        name.into(),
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

/// The port of `name` behind `guard`, once visitors get in.
async fn opened(addr: SocketAddr, name: &str, guard: &Arc<DanteGuard>) -> Shared {
    let (told, mut open) = tokio::sync::watch::channel(false);
    let asked = guard.clone();
    let port = Shared::open(
        addr,
        vec![name.into()],
        move |from, to| !asked.refuse(Side::Https, Ok(to), from),
        move |why| {
            told.send_replace(why.is_none());
        },
    );
    open.wait_for(|open| *open).await.unwrap();
    port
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
    let addr = free_addr();
    let listener = TlsListener::with_limits(
        opened(addr, NAME, &guard).await,
        addr,
        guard.clone(),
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
    let addr = free_addr();
    let guard = Arc::default();
    let port = opened(addr, NAME, &guard).await;
    let listener = TlsListener::new(port, addr, guard, acceptor(&Arc::default()));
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

/// A client that says a whole ClientHello and nothing after it. Before that the
/// connection is wstack's, with a limit of its own.
async fn stalled(server: &Server) -> TcpStream {
    use tokio_rustls::rustls::{ClientConfig, ClientConnection, RootCertStore};
    let config = ClientConfig::builder()
        .with_root_certificates(RootCertStore::empty())
        .with_no_client_auth();
    let mut client = ClientConnection::new(Arc::new(config), NAME.try_into().unwrap()).unwrap();
    let mut hello = Vec::new();
    client.write_tls(&mut hello).unwrap();
    let mut stream = TcpStream::connect(server.addr).await.unwrap();
    stream.write_all(&hello).await.unwrap();
    // The server's answer: the handshake has begun and has its place.
    stream.readable().await.unwrap();
    stream
}

#[tokio::test]
async fn a_stalled_handshake_ends_at_its_limit() {
    let server = server(&[], Duration::from_millis(300), MAX_HANDSHAKES).await;
    let mut client = stalled(&server).await;
    let mut rest = Vec::new();
    // Well before wstack's own 10 s.
    let closed = tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut rest));
    let _ = closed.await.expect("closed by the server");
}

#[tokio::test]
async fn more_handshakes_than_the_most_wait_for_a_free_place() {
    let server = server(&[], Duration::from_secs(60), 2).await;
    let mut open = vec![stalled(&server).await, stalled(&server).await];
    let waits = tokio::time::timeout(Duration::from_secs(1), get_root(&server)).await;
    assert!(waits.is_err(), "both places are taken");
    open.pop();
    let served = tokio::time::timeout(Duration::from_secs(5), get_root(&server));
    let answer = served.await.expect("the place is free");
    assert!(answer.unwrap().ends_with("ok"));
}

/// A program without the port asks for it from the port's own address, which
/// only 127.0.0.1 is here.
fn free_local() -> SocketAddr {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    free.local_addr().unwrap()
}

/// wall-songs has the port and SongPlayer's visitors come through it (#448),
/// and the other way round: whoever has the port, each name leads to its own
/// program, and the caller is the visitor, not the program in between.
#[tokio::test]
async fn two_programs_share_one_port_by_their_names() {
    const OTHER: &str = "wall.example.org";
    let ca = TestCa::make();
    let addr = free_local();
    let mut callers = Vec::new();
    for name in [OTHER, NAME] {
        let dir = tempfile::tempdir().unwrap();
        let pair = ca.stored(dir.path(), name, 90);
        let slot = Arc::new(Slot::default());
        slot.set(Some(keep_of(&dir, name).await));
        let guard = Arc::new(DanteGuard::default());
        let port = opened(addr, name, &guard).await;
        let mut listener = TlsListener::new(port, addr, guard.clone(), acceptor(&slot));
        let (tell, caller) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let (stream, from) = listener.accept().await;
                let _ = tell.send((from, stream));
            }
        });
        callers.push((name, pair.der, caller, guard, dir));
    }
    for (name, der, caller, ..) in &mut callers {
        assert_eq!(&handshake(addr, name, &ca.pem).await.unwrap(), der);
        caller.recv().await.unwrap();
        let visitor = connect(addr, name, &ca.pem).await.unwrap();
        let (from, _) = caller.recv().await.unwrap();
        assert_eq!(from, visitor.get_ref().0.local_addr().unwrap());
    }
    // The first has the port and refuses nobody. The second's own guard is asked
    // for the address the visitor reached, before they were passed on.
    let (_, _, _, guard, _) = &callers[1];
    guard.set_subnets(vec![Cidr::parse("127.0.0.0/8").unwrap()]);
    assert!(handshake(addr, NAME, &ca.pem).await.is_err());
    assert_eq!(guard.refusals(), DanteRefusals { http: 0, https: 1 });
    assert!(handshake(addr, OTHER, &ca.pem).await.is_ok());
}
