//! Tests of the pages' proxy (#415): real connections on loopback, the names
//! and this PC's addresses are the test's.

use axum::Router;
use axum::extract::Request as Asked;
use axum::routing::any;
use sp_core::web_page::WebPageError;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

/// The internet, as [`Net`] knows it: its servers are the test's own.
const FAR: &str = "192.0.2.7";
/// An address of the internet where nobody answers.
const SILENT: &str = "192.0.2.8";
const OWN: &str = "10.77.9.21";
const THIS_PC: Failure = Failure::Address(WebPageError::ThisPc);

#[derive(Default)]
struct Net {
    /// What a name leads to, at each lookup in turn; the last one stays.
    names: Mutex<HashMap<&'static str, Vec<Vec<&'static str>>>>,
    own: Mutex<Vec<&'static str>>,
    lookups: Mutex<Vec<String>>,
    dialled: Mutex<Vec<SocketAddr>>,
}

fn addresses(all: &[&str]) -> Vec<IpAddr> {
    all.iter().map(|a| a.parse().unwrap()).collect()
}

#[async_trait::async_trait]
impl Network for Net {
    fn own(&self) -> io::Result<Vec<IpAddr>> {
        let own = self.own.lock().unwrap();
        if own.is_empty() {
            return Err(io::Error::other("no adapters"));
        }
        Ok(addresses(&own))
    }

    async fn resolve(&self, host: &str) -> io::Result<Vec<IpAddr>> {
        self.lookups.lock().unwrap().push(host.to_string());
        let mut names = self.names.lock().unwrap();
        let Some(turns) = names.get_mut(host) else {
            return Ok(Vec::new());
        };
        let now = if turns.len() > 1 {
            turns.remove(0)
        } else {
            turns[0].clone()
        };
        Ok(addresses(&now))
    }

    async fn connect(&self, server: SocketAddr) -> io::Result<TcpStream> {
        self.dialled.lock().unwrap().push(server);
        if server.ip() == SILENT.parse::<IpAddr>().unwrap() {
            std::future::pending::<()>().await;
        }
        let known = server.ip() == FAR.parse::<IpAddr>().unwrap() || server.ip().is_loopback();
        assert!(known, "dialled {server}");
        TcpStream::connect((Ipv4Addr::LOCALHOST, server.port())).await
    }
}

struct Rig {
    net: &'static Net,
    proxy: Proxy,
    /// A web server that says what it was asked.
    server: u16,
}

async fn rig(names: &[(&'static str, &[&[&'static str]])]) -> Rig {
    rig_for(names, Arc::new(|_, _| Ok(true))).await
}

async fn rig_for(names: &[(&'static str, &[&[&'static str]])], guests: Guests) -> Rig {
    let net: &'static Net = Box::leak(Box::default());
    *net.own.lock().unwrap() = vec![OWN];
    for (name, turns) in names {
        let turns = turns.iter().map(|t| t.to_vec()).collect();
        net.names.lock().unwrap().insert(name, turns);
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let server = listener.local_addr().unwrap().port();
    let say = any(|asked: Asked| async move {
        let (head, body) = asked.into_parts();
        let body = axum::body::to_bytes(body, 1000).await.unwrap();
        let one_hop = head.headers.keys().any(|k| k.as_str().starts_with("proxy"));
        let host = head.headers["host"].to_str().unwrap().to_string();
        let body = String::from_utf8_lossy(&body).to_string();
        let said = format!("{} {} {host} {body} {one_hop}", head.method, head.uri);
        (
            [("connection", "x-hop"), ("x-hop", "1"), ("x-kept", "1")],
            said,
        )
    });
    let app = Router::new().fallback(say);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let proxy = Proxy::start(net, guests).await.unwrap();
    Rig { net, proxy, server }
}

impl Rig {
    async fn raw(&self) -> TcpStream {
        TcpStream::connect((Ipv4Addr::LOCALHOST, self.proxy.port()))
            .await
            .unwrap()
    }

    /// Ask for a tunnel; the status, and the tunnel.
    async fn tunnel(&self, to: &str) -> (u16, TcpStream) {
        let mut stream = self.raw().await;
        let ask = format!("CONNECT {to} HTTP/1.1\r\nHost: {to}\r\n\r\n");
        stream.write_all(ask.as_bytes()).await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await.unwrap());
        }
        let head = String::from_utf8(head).unwrap();
        (head[9..12].parse().unwrap(), stream)
    }

    /// Everything a plain request gets back.
    async fn plain(&self, request: &str) -> String {
        let mut stream = self.raw().await;
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut all = String::new();
        stream.read_to_string(&mut all).await.unwrap();
        all
    }

    async fn get(&self, server: &str) -> String {
        self.plain(&format!(
            "GET http://{server}/ HTTP/1.1\r\nHost: {server}\r\nConnection: close\r\n\r\n"
        ))
        .await
    }

    fn dialled(&self) -> usize {
        self.net.dialled.lock().unwrap().len()
    }
}

#[tokio::test]
async fn a_tunnel_and_a_plain_request_reach_the_server() {
    let rig = rig(&[("a.sk", &[&[FAR]])]).await;
    let server = format!("a.sk:{}", rig.server);
    let (status, mut tunnel) = rig.tunnel(&server).await;
    assert_eq!(status, 200);
    let ask = b"GET /in HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
    tunnel.write_all(ask).await.unwrap();
    let mut all = String::new();
    tunnel.read_to_string(&mut all).await.unwrap();
    assert!(all.ends_with("GET /in x  false"), "{all}");

    let answer = rig
        .plain(&format!(
            "POST http://{server}/p?q=1 HTTP/1.1\r\nHost: {server}\r\nProxy-Connection: x\r\n\
             Content-Length: 4\r\nConnection: close\r\n\r\nbody"
        ))
        .await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let said = format!("POST /p?q=1 {server} body false");
    assert!(answer.ends_with(&said), "{answer}");
    assert!(answer.contains("x-kept"), "{answer}");
    assert!(!answer.contains("x-hop: 1"), "{answer}");
}

#[tokio::test]
async fn a_kept_connection_answers_one_request_after_the_other() {
    let rig = rig(&[("a.sk", &[&[FAR]]), ("b.sk", &[&[FAR]])]).await;
    let mut stream = rig.raw().await;
    for server in ["a.sk", "b.sk", "loop.sk"] {
        let server = format!("{server}:{}", rig.server);
        let ask = format!(
            "GET http://{server}/x HTTP/1.1\r\nHost: {server}\r\n\
             Proxy-Connection: keep-alive\r\n\r\n"
        );
        stream.write_all(ask.as_bytes()).await.unwrap();
        let said = format!("GET /x {server}  false");
        let mut answer = String::new();
        while !answer.ends_with(&said) {
            let mut some = [0; 1000];
            let read = timeout(Duration::from_secs(5), stream.read(&mut some));
            let n = read.await.expect("an answer").unwrap();
            if n == 0 {
                break;
            }
            answer += &String::from_utf8_lossy(&some[..n]);
        }
        assert_eq!(answer.is_empty(), server.starts_with("loop"), "{answer}");
    }
}

#[tokio::test]
async fn nothing_leads_to_this_pc() {
    let rig = rig(&[
        ("loop.sk", &[&["127.0.0.1"]]),
        ("own.sk", &[&[OWN]]),
        ("both.sk", &[&[FAR, OWN]]),
        ("odd.sk", &[&["::ffff:127.0.0.1"]]),
    ])
    .await;
    for host in [
        "127.0.0.1",
        "127.9.9.9",
        "0.0.0.0",
        "[::1]",
        "[::ffff:127.0.0.1]",
        "localhost",
        "LOCALHOST.",
        "a.localhost",
        OWN,
        "loop.sk",
        "own.sk",
        "both.sk",
        "odd.sk",
    ] {
        // The server's port, and the proxy's own.
        for port in [rig.server, rig.proxy.port()] {
            let server = format!("{host}:{port}");
            assert_eq!(rig.tunnel(&server).await.0, 502, "{server}");
            assert_eq!(rig.get(&server).await, "", "{server}");
            let key = server.to_ascii_lowercase();
            assert_eq!(rig.proxy.why(&key, -111), THIS_PC, "{server}");
            assert_eq!(rig.proxy.why(&key, -324), THIS_PC, "{server}");
            assert_eq!(rig.proxy.why(&key, -105), Failure::Network(-105));
        }
    }
    assert_eq!(rig.dialled(), 0);
}

/// Only by the spelling and the port that a page's own address has.
#[tokio::test]
async fn a_program_here_that_was_let_in_is_reached() {
    let rig = rig(&[("loop.sk", &[&["127.0.0.1"]])]).await;
    let named = [
        format!("127.0.0.1:{}", rig.server),
        format!("localhost:{}", rig.server),
    ];
    assert_eq!(rig.tunnel(&named[0]).await.0, 502, "not let in yet");
    rig.proxy.let_in(rig.server);
    for server in &named {
        assert_eq!(rig.tunnel(server).await.0, 200, "{server}");
        assert!(rig.get(server).await.contains(server.as_str()), "{server}");
    }
    let dialled = rig.dialled();
    for server in [
        format!("127.0.0.1:{}", rig.proxy.port()),
        format!("127.0.0.2:{}", rig.server),
        format!("a.localhost:{}", rig.server),
        format!("[::1]:{}", rig.server),
        format!("{OWN}:{}", rig.server),
        format!("loop.sk:{}", rig.server),
    ] {
        assert_eq!(rig.tunnel(&server).await.0, 502, "{server}");
        assert_eq!(rig.proxy.why(&server, -111), THIS_PC, "{server}");
    }
    assert_eq!(rig.dialled(), dialled);
}

#[tokio::test]
async fn a_name_is_looked_up_once_and_what_was_judged_is_dialled() {
    let rig = rig(&[("turns.sk", &[&[FAR], &["127.0.0.1"]])]).await;
    let server = format!("turns.sk:{}", rig.server);
    assert_eq!(rig.tunnel(&server).await.0, 200);
    assert_eq!(*rig.net.lookups.lock().unwrap(), ["turns.sk"]);
    assert_eq!(rig.dialled(), 1);
    // The next connection has its own lookup, and is refused.
    assert_eq!(rig.tunnel(&server).await.0, 502);
    assert_eq!(rig.dialled(), 1);
}

#[tokio::test]
async fn a_new_address_of_this_pc_counts_at_once() {
    let rig = rig(&[("a.sk", &[&[FAR]])]).await;
    let server = format!("a.sk:{}", rig.server);
    assert_eq!(rig.tunnel(&server).await.0, 200);
    *rig.net.own.lock().unwrap() = vec![OWN, FAR];
    assert_eq!(rig.tunnel(&server).await.0, 502);
    assert_eq!(rig.proxy.why(&server, -111), THIS_PC);
    // Its addresses cannot be read: nothing is let through.
    rig.net.own.lock().unwrap().clear();
    assert_eq!(rig.tunnel(&server).await.0, 502);
    assert_eq!(rig.proxy.why(&server, -111), Failure::Unchecked);
    assert_eq!(rig.dialled(), 1);
    // A connection that is made again takes the reason away.
    *rig.net.own.lock().unwrap() = vec![OWN];
    assert_eq!(rig.tunnel(&server).await.0, 200);
    assert_eq!(rig.proxy.why(&server, -111), Failure::Network(-111));
}

#[tokio::test]
async fn an_address_that_does_not_answer_does_not_hold_up_the_next_one() {
    let rig = rig(&[("two.sk", &[&[SILENT, FAR]])]).await;
    let server = format!("two.sk:{}", rig.server);
    let tunnel = timeout(Duration::from_secs(5), rig.tunnel(&server));
    assert_eq!(tunnel.await.expect("in time").0, 200);
}

#[tokio::test]
async fn why_a_server_was_not_reached() {
    let rig = rig(&[("a.sk", &[&[FAR]])]).await;
    let closed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let server = format!("a.sk:{}", closed.local_addr().unwrap().port());
    drop(closed);
    assert_eq!(rig.tunnel(&server).await.0, 502);
    assert_eq!(rig.proxy.why(&server, -111), Failure::Network(-102));
    assert_eq!(rig.get("gone.sk").await, "");
    let gone = Failure::Address(WebPageError::NotFound);
    assert_eq!(rig.proxy.why("gone.sk:80", -324), gone);
    let of = |kind| code(&io::Error::from(kind));
    assert_eq!(of(io::ErrorKind::TimedOut), -118);
    assert_eq!(of(io::ErrorKind::NetworkUnreachable), -106);
    assert_eq!(of(io::ErrorKind::ConnectionReset), -104);
}

#[tokio::test]
async fn what_is_no_request_for_a_server_is_not_answered() {
    let rig = rig(&[("a.sk", &[&[FAR]])]).await;
    for request in [
        "GET / HTTP/1.1\r\nHost: a.sk\r\n\r\n".to_string(),
        format!(
            "GET https://a.sk:{}/ HTTP/1.1\r\nHost: a.sk\r\n\r\n",
            rig.server
        ),
    ] {
        assert_eq!(rig.plain(&request).await, "", "{request}");
    }
    assert_eq!(rig.dialled(), 0);
}

/// Another program of this PC, and one that cannot be told.
#[tokio::test]
async fn only_the_browser_is_served() {
    let answers = [Ok(true), Ok(false), Err("no table".to_string())];
    for answer in answers {
        let asked = Arc::<Mutex<Vec<(SocketAddr, SocketAddr)>>>::default();
        let (seen, said) = (asked.clone(), answer.clone());
        let guests: Guests = Arc::new(move |from, to| {
            seen.lock().unwrap().push((from, to));
            said.clone()
        });
        let rig = rig_for(&[("a.sk", &[&[FAR]])], guests).await;
        let mut stream = rig.raw().await;
        let ends = (stream.local_addr().unwrap(), stream.peer_addr().unwrap());
        let server = format!("a.sk:{}", rig.server);
        let ask = format!("GET http://{server}/ HTTP/1.1\r\nConnection: close\r\n\r\n");
        // A refused one may be closed before all of it is sent.
        let _ = stream.write_all(ask.as_bytes()).await;
        let mut all = Vec::new();
        let _ = stream.read_to_end(&mut all).await;
        let served = answer == Ok(true);
        assert_eq!(all.is_empty(), !served, "{answer:?}");
        assert_eq!(rig.dialled(), usize::from(served), "{answer:?}");
        assert_eq!(*asked.lock().unwrap(), [ends]);
    }
}

#[tokio::test]
async fn failures_are_remembered_up_to_a_bound() {
    let rig = rig(&[]).await;
    for n in 0..=MAX_FAILED {
        assert!(rig.proxy.way.reach(&format!("{n}.sk"), 80).await.is_none());
    }
    assert_eq!(rig.proxy.way.failed().len(), 1);
}

#[tokio::test]
async fn its_end_closes_the_port_and_every_tunnel() {
    let rig = rig(&[("a.sk", &[&[FAR]])]).await;
    let (_, mut tunnel) = rig.tunnel(&format!("a.sk:{}", rig.server)).await;
    let port = rig.proxy.port();
    drop(rig.proxy);
    let mut rest = Vec::new();
    let end = timeout(Duration::from_secs(5), tunnel.read_to_end(&mut rest));
    end.await.expect("the tunnel ends").ok();
    assert!(rest.is_empty());
    assert!(
        TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .is_err()
    );
}

/// A browser that closed its side and a server that keeps its own open for
/// ever held the tunnel, its two buffers and a port for as long.
#[tokio::test(start_paused = true)]
async fn a_tunnel_with_one_side_closed_ends_when_nothing_more_comes() {
    let (mut browser, mut near) = tokio::io::duplex(1024);
    let (mut far, mut server) = tokio::io::duplex(1024);
    let start = tokio::time::Instant::now();
    let after = |s| tokio::time::sleep(Duration::from_secs(s));
    let tunnel = async {
        let ended = tokio::time::timeout(Duration::from_secs(3600), both_ways(&mut near, &mut far));
        ended.await.expect("it ends").unwrap();
        start.elapsed()
    };
    let talk = async {
        // Silent for minutes with both sides open: it stays.
        after(600).await;
        browser.write_all(b"ask").await.unwrap();
        browser.shutdown().await.unwrap();
        let mut asked = Vec::new();
        server.read_to_end(&mut asked).await.unwrap();
        assert_eq!(asked, b"ask");
        // A slow answer comes whole.
        for _ in 0..10 {
            after(20).await;
            server.write_all(b"a").await.unwrap();
        }
        let mut answer = [0; 10];
        browser.read_exact(&mut answer).await.unwrap();
    };
    let (took, ()) = tokio::join!(tunnel, talk);
    let silent = took - Duration::from_secs(800);
    assert!(silent >= Duration::from_secs(30), "{silent:?}");
    assert!(silent <= Duration::from_secs(60), "{silent:?}");
}

#[tokio::test]
async fn a_small_packet_is_sent_at_once() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    assert!(!stream.nodelay().unwrap());
    quick(&stream);
    assert!(stream.nodelay().unwrap());
}

#[tokio::test]
async fn a_side_ends_when_nothing_more_comes() {
    let (one_ended, moved) = (AtomicBool::new(false), AtomicU64::new(0));
    let heard = Heard {
        one_ended: &one_ended,
        moved: &moved,
    };
    let mut said = &b"abc"[..];
    let mut side = Watched(&mut said, heard);
    // The room holds something of before.
    let mut room = [0; 8];
    let mut room = ReadBuf::new(&mut room);
    room.put_slice(b"xy");
    for (ended, all) in [(false, &b"xyabc"[..]), (true, &b"xyabc"[..])] {
        std::future::poll_fn(|cx| Pin::new(&mut side).poll_read(cx, &mut room))
            .await
            .unwrap();
        assert_eq!(room.filled(), all);
        assert_eq!(one_ended.load(Ordering::Relaxed), ended);
        assert_eq!(moved.load(Ordering::Relaxed), 3);
    }
}

#[tokio::test]
async fn a_flush_reaches_the_side() {
    let (one_ended, moved) = (AtomicBool::new(false), AtomicU64::new(0));
    let heard = Heard {
        one_ended: &one_ended,
        moved: &moved,
    };
    let mut held = tokio::io::BufWriter::new(Vec::new());
    let mut side = Watched(&mut held, heard);
    side.write_all(b"abc").await.unwrap();
    side.flush().await.unwrap();
    assert_eq!(held.get_ref(), b"abc");
}

#[test]
fn only_the_first_stranger_is_logged() {
    let seen = AtomicBool::new(false);
    assert!(!first_stranger(&seen, &Ok(true)));
    assert!(first_stranger(&seen, &Ok(false)));
    assert!(!first_stranger(&seen, &Err("gone".into())));
    let seen = AtomicBool::new(false);
    assert!(first_stranger(&seen, &Err("gone".into())));
}

#[test]
fn a_failure_is_news_once_and_the_memory_is_bounded() {
    let mut failed = HashMap::new();
    assert!(remember(&mut failed, "a.sk:443", Failure::Network(-102)));
    assert!(!remember(&mut failed, "a.sk:443", Failure::Network(-102)));
    assert!(remember(&mut failed, "a.sk:443", Failure::Network(-118)));
    for n in 1..200 {
        remember(&mut failed, &format!("{n}.sk:443"), THIS_PC);
    }
    assert_eq!(failed.len(), 200);
    remember(&mut failed, "b.sk:443", THIS_PC);
    assert_eq!(failed.len(), 1);
}
