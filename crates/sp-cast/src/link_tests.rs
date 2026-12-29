use super::*;
use std::net::TcpListener;
use std::thread::JoinHandle;
use tungstenite::protocol::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;

/// A server on the loopback that runs `serve` on its first socket.
fn server<T: Send + 'static>(
    serve: impl FnOnce(WebSocket<TcpStream>) -> T + Send + 'static,
) -> (String, JoinHandle<T>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let thread = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        serve(tungstenite::accept(stream).unwrap())
    });
    (addr, thread)
}

/// Poll until it fails, at most 5 s.
fn end_of(link: &mut Link) -> String {
    let started = Instant::now();
    loop {
        if let Err(why) = link.poll() {
            return why;
        }
        assert!(started.elapsed() < WAIT, "the session did not end");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn messages_arrive_in_order_and_the_goodbye_is_seen() {
    let (addr, thread) = server(|mut ws| {
        let mut got = Vec::new();
        loop {
            match ws.read().unwrap() {
                Message::Close(_) => return got,
                m => got.push(m),
            }
        }
    });
    let mut link = Link::open(&addr).unwrap();
    link.send(Out::Text("hello".into())).unwrap();
    link.poll().unwrap();
    link.send(Out::Binary(vec![1, 2, 3])).unwrap();
    link.close();
    assert_eq!(
        thread.join().unwrap(),
        [Message::text("hello"), Message::binary(vec![1, 2, 3])]
    );
}

#[test]
fn the_servers_reason_is_passed_on() {
    let (addr, thread) = server(|mut ws| {
        ws.send(Message::text("{}")).unwrap();
        ws.close(Some(CloseFrame {
            code: CloseCode::Library(4000),
            reason: "už zdieľa: iPhone".into(),
        }))
        .unwrap();
        while ws.read().is_ok() {}
    });
    let mut link = Link::open(&addr).unwrap();
    assert_eq!(
        end_of(&mut link),
        "SongPlayer closed the session: už zdieľa: iPhone"
    );
    drop(link);
    thread.join().unwrap();
}

#[test]
fn a_quiet_cast_sends_a_sign_of_life() {
    let (addr, thread) = server(|mut ws| {
        assert_eq!(ws.read().unwrap(), Message::text("hello"));
        ws.read().unwrap()
    });
    let mut link = Link::open(&addr).unwrap();
    // Nothing before the hello: the server would refuse it.
    link.poll().unwrap();
    assert_eq!(link.sent, None);
    link.send(Out::Text("hello".into())).unwrap();
    link.poll().unwrap();
    link.sent = Instant::now().checked_sub(HEARTBEAT);
    link.poll().unwrap();
    assert_eq!(thread.join().unwrap(), Message::text(r#"{"type":"alive"}"#));
}

#[test]
fn a_dead_server_is_an_error() {
    let addr = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().to_string()
    };
    assert!(Link::open(&addr).is_err());
    let (addr, thread) = server(drop);
    let mut link = Link::open(&addr).unwrap();
    thread.join().unwrap();
    assert!(end_of(&mut link).contains("the connection to SongPlayer ended"));
}

/// A socket dropped with data unread is reset: the read fails with an error
/// of the system, which is no "nothing there yet".
#[test]
fn a_reset_connection_ends_the_session() {
    let (addr, thread) = server(|ws| while ws.get_ref().peek(&mut [0]).unwrap() == 0 {});
    let mut link = Link::open(&addr).unwrap();
    link.send(Out::Text("hello".into())).unwrap();
    thread.join().unwrap();
    assert!(
        link.poll().is_err(),
        "seen at the first look, not at a later one"
    );
}
