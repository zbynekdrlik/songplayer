//! A whole phone over real TCP: the requests ScreenStream sends, its RTP
//! packets, and what of it reaches the share.

use std::net::TcpListener;
use std::sync::atomic::AtomicI64;
use std::thread::JoinHandle;

use base64::Engine as _;

use super::*;
use crate::screen_share::rtsp::offer::tests::SCREENSTREAM;
use crate::screen_share::rtsp::sound::tests::encoded_tone;

const IDR: &[u8] = &[0x65, 0x88, 0x84, 0x00];

struct Rig {
    phone: TcpStream,
    shared: Arc<ShareShared>,
    phones: Arc<Phones>,
    clock: Arc<AtomicI64>,
    server: JoinHandle<Result<(), String>>,
}

impl Rig {
    fn on(shared: Arc<ShareShared>) -> Rig {
        Rig::with(shared, Arc::new(Phones::default()))
    }

    fn with(shared: Arc<ShareShared>, phones: Arc<Phones>) -> Rig {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let phone = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        phone
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let (stream, _) = listener.accept().unwrap();
        let clock = Arc::new(AtomicI64::new(50_000_000));
        let (s, p, c) = (shared.clone(), phones.clone(), clock.clone());
        let server = std::thread::spawn(move || {
            serve(stream, s, p, "4711".into(), &|| c.load(Ordering::SeqCst))
        });
        Rig {
            phone,
            shared,
            phones,
            clock,
            server,
        }
    }

    fn new() -> Rig {
        Rig::on(Arc::new(ShareShared::default()))
    }

    /// Ask, and return the answer's status line.
    fn ask(&mut self, line: &str, headers: &str, pin: &str, body: &str) -> String {
        let code = base64::engine::general_purpose::STANDARD.encode(format!("tv:{pin}"));
        let r = format!(
            "{line} RTSP/1.0\r\nCSeq: 1\r\nAuthorization: Basic {code}\r\n{headers}\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        self.phone.write_all(r.as_bytes()).unwrap();
        let mut answer = Vec::new();
        let mut byte = [0u8];
        while !answer.ends_with(b"\r\n\r\n") {
            self.phone.read_exact(&mut byte).unwrap();
            answer.push(byte[0]);
        }
        let text = String::from_utf8(answer).unwrap();
        text.lines().next().unwrap().to_string()
    }

    fn record(&mut self) -> String {
        let url = "rsp://h/tv".replace("rsp", "rtsp");
        let sdp = "Content-Type: application/sdp\r\n";
        self.ask(&format!("ANNOUNCE {url}"), sdp, "4711", SCREENSTREAM);
        for (track, ch) in [(0, "0-1"), (1, "2-3")] {
            let t = format!("Transport: RTP/AVP/TCP;unicast;interleaved={ch};mode=record\r\n");
            self.ask(&format!("SETUP {url}/trackID={track}"), &t, "4711", "");
        }
        self.ask(&format!("RECORD {url}"), "", "4711", "")
    }

    fn packet(&mut self, channel: u8, ssrc: u32, seq: u16, ts: u32, payload: &[u8]) {
        let mut d = vec![0x80, 0x80 | 96];
        d.extend_from_slice(&seq.to_be_bytes());
        d.extend_from_slice(&ts.to_be_bytes());
        d.extend_from_slice(&ssrc.to_be_bytes());
        d.extend_from_slice(payload);
        let mut framed = vec![b'$', channel];
        framed.extend_from_slice(&(d.len() as u16).to_be_bytes());
        framed.extend_from_slice(&d);
        self.phone.write_all(&framed).unwrap();
    }
}

/// The server let its phone go (bounded).
fn ended(server: JoinHandle<Result<(), String>>) {
    until(|| server.is_finished());
    server.join().unwrap().unwrap();
}

/// Wait for what another thread does (bounded; the assertion follows).
fn until(done: impl Fn() -> bool) {
    let from = std::time::Instant::now();
    while !done() && from.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(done());
}

#[test]
fn a_phones_picture_and_sound_reach_the_share_and_its_goodbye_frees_it() {
    let mut rig = Rig::new();
    assert_eq!(rig.record(), "RTSP/1.0 200 OK");
    let s = rig.shared.session().unwrap();
    assert_eq!((s.name.as_str(), s.audio_rate), (RTSP.name, Some(48_000)));
    rig.packet(0, 5, 1, 900_000, IDR);
    for (i, p) in encoded_tone(opus::Channels::Stereo, 10).iter().enumerate() {
        rig.packet(2, 6, i as u16, 480_000 + 960 * i as u32, p);
    }
    rig.packet(1, 5, 0, 0, b"rtcp"); // a sender report: nobody's packet
    rig.packet(2, 6, 10, 489_600, &[0x03, 0x00]); // no Opus
    rig.phone.write_all(b"$\x02\x00\x03abc").unwrap(); // no RTP
    let counts = rig.phones.clone();
    until(|| lock(&counts.counts).bad_sound == 2);
    let c = *lock(&rig.phones.counts);
    assert_eq!((c.cast.video_packets, c.cast.audio_packets), (1, 10));
    assert_eq!((c.cast.bad_packets, c.cast.relays), (0, 0));
    assert_eq!((c.cast.units, c.connections), (1, 1));
    assert_eq!(rig.shared.video().received(), 1);
    assert_eq!(rig.shared.status().sound_frames, 9_600);

    let url = "TEARDOWN rtsp://h/tv";
    assert_eq!(rig.ask(url, "", "4711", ""), "RTSP/1.0 200 OK");
    ended(rig.server);
    assert!(rig.shared.session().is_none());
}

/// The status counts over every phone since the start, never over the last.
#[test]
fn a_second_cast_counts_on_from_the_first() {
    let phones = Arc::new(Phones::default());
    let shared = Arc::new(ShareShared::default());
    for n in 1..=2 {
        let mut rig = Rig::with(shared.clone(), phones.clone());
        assert_eq!(rig.record(), "RTSP/1.0 200 OK");
        rig.packet(0, 5, 1, 900_000, IDR);
        rig.packet(0, 5, 2, 903_000, IDR);
        rig.ask("TEARDOWN rtsp://h/tv", "", "4711", "");
        ended(rig.server);
        let c = lock(&phones.counts).cast;
        assert_eq!((c.video_packets, c.units), (2 * n, 2 * n));
    }
}

#[test]
fn every_number_of_a_cast_is_added_by_its_change() {
    let f = |n: u64| FeedCounts {
        video_packets: n,
        audio_packets: 2 * n,
        bad_packets: 3 * n,
        filled_frames: 4 * n,
        stale_frames: 5 * n,
        relays: 6 * n,
        sound_moves: 7 * n,
        ..FeedCounts::default()
    };
    let d = |n: u64| DepayCounts {
        units: 8 * n,
        broken: 9 * n,
        ..DepayCounts::default()
    };
    let of = |n| CastCounts::of(&f(n), &d(n));
    let mut all = of(100);
    all.add(&of(5), &of(3));
    assert_eq!(all, of(102));
}

/// Whoever does not know the PIN holds no place for long.
#[test]
fn a_connection_without_the_pin_is_closed_in_time() {
    let mut rig = Rig::new();
    let ask = |rig: &mut Rig| {
        let r = b"OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n\r\n";
        rig.phone.write_all(r).unwrap();
        let mut answer = Vec::new();
        let mut byte = [0u8];
        while !answer.ends_with(b"\r\n\r\n") {
            rig.phone.read_exact(&mut byte).unwrap();
            answer.push(byte[0]);
        }
        assert!(answer.starts_with(b"RTSP/1.0 401"));
    };
    // the first answer shows that the server read its start off the clock
    ask(&mut rig);
    // reads that wait in vain change nothing
    std::thread::sleep(3 * WAKE);
    rig.clock.fetch_add(LOGIN_US - 1, Ordering::SeqCst);
    // answered: the connection stood when its time was all but over
    ask(&mut rig);
    ask(&mut rig);
    rig.clock.fetch_add(1, Ordering::SeqCst);
    ended(rig.server);
}

#[test]
fn a_login_has_its_whole_time_and_all_its_bytes() {
    assert!(!login_is_over(LOGIN_US - 1, MAX_LOGIN_BYTES));
    assert!(login_is_over(LOGIN_US, 0));
    assert!(login_is_over(0, MAX_LOGIN_BYTES + 1));
}

#[test]
fn a_connection_without_the_pin_may_not_pile_up_bytes() {
    let mut rig = Rig::new();
    let head = "ANNOUNCE rtsp://h/tv RTSP/1.0\r\nContent-Length: 60000\r\n\r\n";
    let mut r = head.as_bytes().to_vec();
    r.resize(MAX_LOGIN_BYTES + 1, b'a');
    rig.phone.write_all(&r).unwrap();
    ended(rig.server);
}

#[test]
fn a_wrong_pin_is_answered_counted_and_hung_up_on() {
    let mut rig = Rig::new();
    let line = rig.ask("OPTIONS rtsp://h/tv", "", "0000", "");
    assert_eq!(line, "RTSP/1.0 401 Unauthorized");
    ended(rig.server);
    assert_eq!(lock(&rig.phones.counts).wrong_pins, 1);
    assert!(rig.shared.session().is_none());
}

#[test]
fn packets_before_the_recording_start_nothing() {
    let mut rig = Rig::new();
    rig.packet(0, 5, 1, 0, IDR);
    let line = rig.ask("OPTIONS rtsp://h/tv", "", "4711", "");
    assert_eq!(line, "RTSP/1.0 200 OK");
    assert!(rig.shared.session().is_none());
}

/// A phone that walked out of the Wi-Fi says nothing; one that only shows a
/// still picture says it is alive.
#[test]
fn a_silent_phone_is_let_go_and_a_sign_of_life_keeps_it() {
    let mut rig = Rig::new();
    rig.record();
    rig.clock.fetch_add(RTSP.idle_end_us - 1, Ordering::SeqCst);
    let line = rig.ask("GET_PARAMETER rtsp://h/tv", "", "4711", "");
    assert_eq!(line, "RTSP/1.0 200 OK");
    rig.clock.fetch_add(RTSP.idle_end_us - 1, Ordering::SeqCst);
    let line = rig.ask("GET_PARAMETER rtsp://h/tv", "", "4711", "");
    assert_eq!(line, "RTSP/1.0 200 OK");
    assert!(rig.shared.session().is_some());
    rig.clock.fetch_add(RTSP.idle_end_us, Ordering::SeqCst);
    ended(rig.server);
    assert!(rig.shared.session().is_none());
}

#[test]
fn a_second_phone_is_told_that_somebody_shares() {
    let mut first = Rig::new();
    first.record();
    let mut second = Rig::on(first.shared.clone());
    let line = second.record();
    assert_eq!(line, "RTSP/1.0 503 Somebody else is sharing now");
    drop(second.phone);
    ended(second.server);
    assert!(first.shared.session().is_some(), "the first one goes on");
    first.phones.stop.store(true, Ordering::Relaxed);
    ended(first.server);
    assert!(first.shared.session().is_none());
}

#[test]
fn bytes_that_are_neither_end_the_connection() {
    let mut rig = Rig::new();
    rig.phone.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
    ended(rig.server);
}

#[test]
fn a_piece_is_whole_or_waited_for() {
    assert_eq!(piece(b""), Piece::Part);
    assert_eq!(piece(b"$"), Piece::Part);
    assert_eq!(piece(b"$\x02\x00\x03ab"), Piece::Part);
    let whole = Piece::Packet { channel: 2, end: 7 };
    assert_eq!(piece(b"$\x02\x00\x03abcOPT"), whole);
    assert_eq!(piece(b"\r\nOPTIONS"), Piece::Request { end: 2 });
    let r = b"OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n\r\n";
    assert_eq!(piece(r), Piece::Request { end: r.len() });
    assert_eq!(piece(&r[..r.len() - 1]), Piece::Part);
    assert_eq!(piece(b"\x00\x01\x02\x03\r\n\r\n"), Piece::Broken);
}

/// A request that never ends is not collected without a limit.
#[test]
fn a_request_over_the_limit_is_broken() {
    let head = b"ANNOUNCE rtsp://h/tv RTSP/1.0\r\nContent-Length: 9000000\r\n\r\n";
    let mut buf = head.to_vec();
    buf.resize(MAX_REQUEST_BYTES - 1, b'a');
    assert_eq!(piece(&buf), Piece::Part);
    buf.push(b'a');
    assert_eq!(piece(&buf), Piece::Broken);
}
