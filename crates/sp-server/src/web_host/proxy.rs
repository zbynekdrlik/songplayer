//! The page host's only way to the network (#415). The browser is told to use
//! this HTTP proxy for everything it opens: pages, their parts, each redirect,
//! `fetch`, service workers and WebSockets.
//!
//! For each connection the server's name is looked up here, once, judged by
//! `presentation::web_address` with this PC's addresses of that moment, and
//! the very addresses that were judged are dialled. So no name can lead to
//! this PC between the check and the use, and nothing asks the network past
//! the check. What the browser sends is not kept or logged but for the names
//! of refused servers.
//!
//! A program on this PC is reached only where a page's own address named it
//! ([`Proxy::let_in`]), by that spelling and that port.
//!
//! It listens on loopback, only while a host runs, and serves only the
//! processes of that host ([`Guests`]). WebRTC's own media
//! (UDP) does not go through a proxy.

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures::stream::{FuturesUnordered, StreamExt};
use http_body_util::{Either, Empty};
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, Uri};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, copy_bidirectional_with_sizes};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};
use tracing::{debug, warn};

use super::pages::Failure;
use crate::presentation::web_address::{AddressError, Network, find, outright};

/// How long a server may take to answer the first call.
const DIAL_WAITS: Duration = Duration::from_secs(10);
/// A name's next address is tried this long after the one before it.
const NEXT_ADDRESS: Duration = Duration::from_millis(250);
/// Servers whose failure is remembered.
const MAX_FAILED: usize = 200;
const TUNNEL_BUFFER: usize = 65_536;
/// A tunnel with one side closed ends after this long without a word (at most
/// twice as long: it is looked at once in this time).
const LAST_WORDS: Duration = Duration::from_secs(30);

/// Chromium's codes (net_error_list.h) for what happened to a connection.
const NO_NETWORK: i32 = -106;
const REFUSED: i32 = -102;
const NO_ANSWER: i32 = -118;
const NOT_CONNECTED: i32 = -104;
/// What the browser says when this proxy gave it no connection: for a tunnel
/// and for a plain request.
const TUNNEL_FAILED: i32 = -111;
const NO_REPLY: i32 = -324;

/// Whether the connection from the first address (its program's) to the second
/// (the proxy's) is the browser's.
pub type Guests = Arc<dyn Fn(SocketAddr, SocketAddr) -> Result<bool, String> + Send + Sync>;

/// The running proxy. Dropping it ends it with all its connections.
pub struct Proxy {
    port: u16,
    way: Arc<Way>,
    _alive: watch::Sender<()>,
}

/// The way out, shared by all connections.
struct Way {
    network: &'static dyn Network,
    guests: Guests,
    /// One that is not the browser was refused: said once.
    stranger: AtomicBool,
    /// Why a server (`name:port`) could not be reached the last time.
    failed: Mutex<HashMap<String, Failure>>,
    /// Ports of this PC that a page's own address named.
    local: Mutex<HashSet<u16>>,
    /// Closed when the proxy is gone.
    gone: watch::Receiver<()>,
}

type Body = Either<Incoming, Empty<Bytes>>;

/// The browser gets no answer; its connection is closed.
#[derive(Debug, thiserror::Error)]
#[error("no answer")]
struct Unanswered;

impl Proxy {
    pub async fn start(network: &'static dyn Network, guests: Guests) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let (alive, gone) = watch::channel(());
        let way = Arc::new(Way {
            network,
            guests,
            stranger: AtomicBool::new(false),
            failed: Mutex::default(),
            local: Mutex::default(),
            gone,
        });
        way.spawn(listen(listener, way.clone()));
        Ok(Self {
            port,
            way,
            _alive: alive,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// From now on the browser reaches the program on this PC's `port`.
    pub fn let_in(&self, port: u16) {
        self.way.local().insert(port);
    }

    /// Why a page of `server` (`name:port`) did not load, when the browser
    /// says `code`.
    pub fn why(&self, server: &str, code: i32) -> Failure {
        let ours = matches!(code, TUNNEL_FAILED | NO_REPLY);
        let known = self.way.failed().get(server).copied();
        known.filter(|_| ours).unwrap_or(Failure::Network(code))
    }
}

async fn listen(listener: TcpListener, way: Arc<Way>) {
    loop {
        match listener.accept().await {
            Ok((browser, _)) => way.spawn(serve(browser, way.clone())),
            Err(e) => {
                warn!(%e, "web proxy: a connection was not taken");
                sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// One connection of the browser. Another program's is closed without a word.
async fn serve(browser: TcpStream, way: Arc<Way>) {
    if !way.is_guest(&browser) {
        return;
    }
    quick(&browser);
    let answer = service_fn(|request| answer(request, way.clone()));
    let served = hyper::server::conn::http1::Builder::new()
        .preserve_header_case(true)
        .serve_connection(TokioIo::new(browser), answer)
        .with_upgrades();
    if let Err(e) = served.await {
        debug!(%e, "web proxy: a connection of the browser ended");
    }
}

async fn answer(request: Request<Incoming>, way: Arc<Way>) -> Result<Response<Body>, Unanswered> {
    if request.method() == Method::CONNECT {
        let status = match target(request.uri(), None) {
            None => StatusCode::BAD_REQUEST,
            Some((host, port)) => match way.reach(host, port).await {
                Some(server) => {
                    way.spawn(tunnel(request, server));
                    StatusCode::OK
                }
                None => StatusCode::BAD_GATEWAY,
            },
        };
        let mut response = Response::new(Either::Right(Empty::new()));
        *response.status_mut() = status;
        return Ok(response);
    }
    forward(request, &way).await.ok_or(Unanswered)
}

/// The server a request is for. Only `http` comes outside of a tunnel, and a
/// request without a server is for this proxy itself: not answered.
fn target(uri: &Uri, plain: Option<u16>) -> Option<(&str, u16)> {
    if plain.is_some() && uri.scheme_str() != Some("http") {
        return None;
    }
    Some((uri.host()?, uri.port_u16().or(plain)?))
}

async fn tunnel(request: Request<Incoming>, mut server: TcpStream) {
    let ended = match hyper::upgrade::on(request).await {
        Ok(browser) => {
            let mut browser = TokioIo::new(browser);
            both_ways(&mut browser, &mut server)
                .await
                .map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    };
    if let Err(e) = ended {
        debug!(e, "web proxy: a tunnel broke");
    }
}

/// Everything in both directions, until both have ended, or one has and the
/// other said nothing for [`LAST_WORDS`]: a side that is only half closed may
/// stay so for ever.
async fn both_ways<A, B>(browser: &mut A, server: &mut B) -> io::Result<()>
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    let sizes = TUNNEL_BUFFER;
    let (one_ended, moved) = (AtomicBool::new(false), AtomicU64::new(0));
    let heard = Heard {
        one_ended: &one_ended,
        moved: &moved,
    };
    let (mut browser, mut server) = (Watched(browser, heard), Watched(server, heard));
    let silence = async {
        let mut before = 0;
        loop {
            tokio::time::sleep(LAST_WORDS).await;
            if one_ended.load(Ordering::Relaxed) && moved.load(Ordering::Relaxed) == before {
                break;
            }
            before = moved.load(Ordering::Relaxed);
        }
    };
    tokio::select! {
        done = copy_bidirectional_with_sizes(&mut browser, &mut server, sizes, sizes) => {
            done.map(|_| ())
        }
        () = silence => Ok(()),
    }
}

/// What a tunnel's two sides said.
#[derive(Clone, Copy)]
struct Heard<'a> {
    one_ended: &'a AtomicBool,
    moved: &'a AtomicU64,
}

/// One side of a tunnel; what it says is noted.
struct Watched<'a, S>(&'a mut S, Heard<'a>);

impl<S: AsyncRead + Unpin> AsyncRead for Watched<'_, S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut *self.0).poll_read(cx, buf);
        if matches!(read, Poll::Ready(Ok(()))) {
            let came = (buf.filled().len() - before) as u64;
            if came == 0 {
                self.1.one_ended.store(true, Ordering::Relaxed);
            }
            self.1.moved.fetch_add(came, Ordering::Relaxed);
        }
        read
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Watched<'_, S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut *self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0).poll_shutdown(cx)
    }
}

/// One plain request, on a connection of its own.
async fn forward(mut request: Request<Incoming>, way: &Way) -> Option<Response<Body>> {
    let uri = request.uri().clone();
    let (host, port) = target(&uri, Some(80))?;
    let server = way.reach(host, port).await?;
    let broke = |e: hyper::Error| debug!(%e, "web proxy: a plain request broke");
    let (mut send, connection) = hyper::client::conn::http1::Builder::new()
        .preserve_header_case(true)
        .handshake(TokioIo::new(server))
        .await
        .map_err(broke)
        .ok()?;
    way.spawn(async move {
        if let Err(e) = connection.await {
            debug!(%e, "web proxy: a server's connection broke");
        }
    });
    // The server is asked as if by the browser itself: a path, no proxy.
    let path = uri.path_and_query().map_or("/", |p| p.as_str());
    *request.uri_mut() = path.parse().ok()?;
    own_connection(request.headers_mut());
    if !request.headers().contains_key(header::HOST) {
        let host = HeaderValue::from_str(uri.authority()?.as_str()).ok()?;
        request.headers_mut().insert(header::HOST, host);
    }
    let mut response = send.send_request(request).await.map_err(broke).ok()?;
    own_connection(response.headers_mut());
    Some(response.map(Either::Left))
}

/// Without the headers that speak of one connection only.
fn own_connection(headers: &mut HeaderMap) {
    let named: Vec<String> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(',').map(|n| n.trim().to_ascii_lowercase()))
        .collect();
    for name in named {
        headers.remove(name);
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-connection",
        "proxy-authorization",
        "upgrade",
    ] {
        headers.remove(name);
    }
}

fn quick(stream: &TcpStream) {
    if let Err(e) = stream.set_nodelay(true) {
        debug!(%e, "web proxy: TCP_NODELAY");
    }
}

/// Keep why `server` is not reached; whether that is new.
fn remember(failed: &mut HashMap<String, Failure>, server: &str, why: Failure) -> bool {
    if failed.len() >= MAX_FAILED {
        failed.clear();
    }
    failed.insert(server.to_string(), why) != Some(why)
}

/// Whether this is the first connection that is not the browser's: only that
/// one is logged.
fn first_stranger(seen: &AtomicBool, known: &Result<bool, String>) -> bool {
    known != &Ok(true) && !seen.swap(true, Ordering::Relaxed)
}

impl Way {
    fn is_guest(&self, browser: &TcpStream) -> bool {
        let ends = browser
            .peer_addr()
            .and_then(|from| Ok((from, browser.local_addr()?)));
        let known = ends
            .map_err(|e| e.to_string())
            .and_then(|(from, to)| (self.guests)(from, to));
        if first_stranger(&self.stranger, &known) {
            warn!(
                ?known,
                "web proxy: a connection is not the browser's - refused"
            );
        }
        known == Ok(true)
    }

    /// Run `work` until it is done or the proxy is gone.
    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        let mut gone = self.gone.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = gone.changed() => {}
                () = work => {}
            }
        });
    }

    fn failed(&self) -> std::sync::MutexGuard<'_, HashMap<String, Failure>> {
        self.failed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn local(&self) -> std::sync::MutexGuard<'_, HashSet<u16>> {
        self.local.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where `host` is: not this PC, but for a port that was let in.
    async fn find(&self, host: &str, port: u16) -> Result<Vec<IpAddr>, AddressError> {
        if let Some(here) = outright(host)
            && self.local().contains(&port)
        {
            return Ok(here);
        }
        find(host, self.network).await
    }

    /// A connection to `host`, unless it may not be reached.
    async fn reach(&self, host: &str, port: u16) -> Option<TcpStream> {
        let result = match self.find(host, port).await {
            Ok(found) => self.dial(&found, port).await,
            Err(AddressError::Refused(why)) => Err(Failure::Address(why)),
            Err(e @ AddressError::Own(_)) => {
                warn!(%e, "web proxy: a server could not be checked - refused");
                Err(Failure::Unchecked)
            }
        };
        let server = format!("{}:{port}", host.to_ascii_lowercase());
        let mut failed = self.failed();
        match result {
            Ok(stream) => {
                failed.remove(&server);
                quick(&stream);
                Some(stream)
            }
            Err(why) => {
                // Said once, not at each try. A server's name, never the
                // address of a page: that can hold a password.
                if remember(&mut failed, &server, why) {
                    warn!(server, ?why, "web proxy: a server is not reached");
                }
                None
            }
        }
    }

    /// The first of the addresses that answers.
    async fn dial(&self, found: &[IpAddr], port: u16) -> Result<TcpStream, Failure> {
        let mut tries: FuturesUnordered<_> = (0u32..)
            .zip(found)
            .map(|(n, ip)| async move {
                sleep(NEXT_ADDRESS * n).await;
                self.network.connect(SocketAddr::new(*ip, port)).await
            })
            .collect();
        let first = async {
            let mut last = io::Error::from(io::ErrorKind::NotFound);
            while let Some(result) = tries.next().await {
                match result {
                    Ok(stream) => return Ok(stream),
                    Err(e) => last = e,
                }
            }
            Err(last)
        };
        match timeout(DIAL_WAITS, first).await {
            Ok(result) => result.map_err(|e| Failure::Network(code(&e))),
            Err(_) => Err(Failure::Network(NO_ANSWER)),
        }
    }
}

fn code(e: &io::Error) -> i32 {
    match e.kind() {
        io::ErrorKind::ConnectionRefused => REFUSED,
        io::ErrorKind::TimedOut => NO_ANSWER,
        io::ErrorKind::NetworkUnreachable | io::ErrorKind::NetworkDown => NO_NETWORK,
        _ => NOT_CONNECTED,
    }
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod tests;
