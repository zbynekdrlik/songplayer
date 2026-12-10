use std::sync::Arc;

use sp_core::screen_share::{KIND_AUDIO, KIND_VIDEO_DELTA, KIND_VIDEO_KEY, encode_frame};

use super::{CLOSE_BAD, CLOSE_BUSY, Incoming, Session};
use crate::screen_share::ShareShared;
use crate::screen_share::tests::logged;

const HELLO: &str = r#"{"type":"hello","name":"Chrome Windows","video":{"codec":"avc1.42E028","width":1280,"height":720},"audio":{"rate":48000,"channels":2}}"#;

#[test]
fn a_hello_starts_the_session_and_frames_reach_the_buffers() {
    let shared = Arc::new(ShareShared::default());
    let mut s = Session::new(shared.clone());
    assert_eq!(s.generation(), None);
    assert!(Arc::ptr_eq(s.shared(), &shared));
    s.on_message(Incoming::Text(HELLO), 0).unwrap();
    assert_eq!(s.generation(), Some(1));
    assert_eq!(shared.session().unwrap().name, "Chrome Windows");
    let key = encode_frame(KIND_VIDEO_KEY, 1_000, b"\x00\x00\x00\x01e");
    s.on_message(Incoming::Binary(&key), 50_000).unwrap();
    let delta = encode_frame(KIND_VIDEO_DELTA, 34_000, b"\x00\x00\x00\x01A");
    s.on_message(Incoming::Binary(&delta), 90_000).unwrap();
    assert_eq!(shared.video().queued(), 2);
    let (generation, first) = shared.video().next_to_decode().unwrap();
    assert_eq!(generation, 1);
    assert!(first.key);
    assert_eq!(
        (first.ts_us, first.data.as_slice()),
        (1_000, &b"\x00\x00\x00\x01e"[..])
    );
    assert_eq!(shared.arrival_play_ts(100_000, 0), Some(51_000));
    let pcm = encode_frame(KIND_AUDIO, 2_000, &[0x00, 0x40, 0x00, 0xc0]);
    s.on_message(Incoming::Binary(&pcm), 0).unwrap();
    let mut out = Vec::new();
    assert_eq!(shared.playout().take(1, &mut out), 1);
    assert_eq!(out, vec![0.5, -0.5]);
    assert_eq!(shared.playout().ts_at(0), Some(2_000));
    // A later text message is ignored.
    s.on_message(Incoming::Text("{}"), 0).unwrap();
}

#[test]
fn a_wrong_first_message_closes_the_session() {
    let shared = Arc::new(ShareShared::default());
    let mut s = Session::new(shared.clone());
    let e = s.on_message(Incoming::Binary(&[1, 2, 3]), 0).unwrap_err();
    assert_eq!(e.code, CLOSE_BAD);
    let e = s
        .on_message(Incoming::Text("{\"type\":\"bye\"}"), 0)
        .unwrap_err();
    assert_eq!(e.code, CLOSE_BAD);
    assert!(shared.session().is_none());
}

#[test]
fn a_bad_frame_closes_the_session() {
    let shared = Arc::new(ShareShared::default());
    let mut s = Session::new(shared.clone());
    s.on_message(Incoming::Text(HELLO), 0).unwrap();
    let e = s
        .on_message(Incoming::Binary(&encode_frame(9, 0, b"x")), 0)
        .unwrap_err();
    assert_eq!(e.code, CLOSE_BAD);
    assert!(e.reason.contains('9'), "{}", e.reason);
}

#[test]
fn a_second_sharer_is_refused_with_who_shares() {
    let shared = Arc::new(ShareShared::default());
    let mut first = Session::new(shared.clone());
    first.on_message(Incoming::Text(HELLO), 0).unwrap();
    let mut second = Session::new(shared.clone());
    let e = second.on_message(Incoming::Text(HELLO), 0).unwrap_err();
    assert_eq!(e.code, CLOSE_BUSY);
    assert_eq!(e.reason, "už zdieľa: Chrome Windows");
    // The refused one ending leaves the first in place.
    drop(second);
    assert!(shared.session().is_some());
    first.end();
    assert!(shared.session().is_none());
    assert_eq!(first.generation(), None);
}

#[test]
fn dropping_a_session_releases_it() {
    let shared = Arc::new(ShareShared::default());
    {
        let mut s = Session::new(shared.clone());
        s.on_message(Incoming::Text(HELLO), 0).unwrap();
        assert!(shared.session().is_some());
    }
    assert!(shared.session().is_none());
}

#[test]
fn a_long_close_reason_is_cut_to_fit_a_close_frame() {
    let shared = Arc::new(ShareShared::default());
    let mut s = Session::new(shared);
    let long = format!(
        r#"{{"type":"hello","video":{{"codec":"{}","width":2,"height":2}}}}"#,
        "x".repeat(300)
    );
    let e = s.on_message(Incoming::Text(&long), 0).unwrap_err();
    assert_eq!(e.reason.len(), 123);
    // In bytes, at a whole character; and one line, whatever the client sent.
    let wide = long.replace(&"x".repeat(300), &"\u{17e}".repeat(300));
    let e = s.on_message(Incoming::Text(&wide), 0).unwrap_err();
    assert!((120..=123).contains(&e.reason.len()), "{}", e.reason);
    let e = super::bad("one\ntwo".to_string());
    assert_eq!(e.reason, "one two");
}

/// #360 review: what a client wrote reached the log at any length.
#[test]
fn a_refused_hello_logs_a_bounded_line() {
    let text = logged(|| {
        let codec = HELLO.replace("42E028", &"4".repeat(100_000));
        let width = HELLO.replace("1280", &format!("{:?}", "y".repeat(100_000)));
        for text in [codec, width] {
            let mut s = Session::new(Arc::new(ShareShared::default()));
            let e = s.on_message(Incoming::Text(&text), 0).unwrap_err();
            assert_eq!(e.code, CLOSE_BAD);
        }
    });
    assert!(text.contains("closing the session"), "{text}");
    assert!(text.len() < 1_000, "{} bytes logged", text.len());
}

#[test]
fn silence_take_back_and_a_rate_reach_the_buffer_a_beat_does_nothing() {
    use sp_core::screen_share::{KIND_SILENCE, KIND_TAKE_BACK};
    let shared = Arc::new(ShareShared::default());
    let mut s = Session::new(shared.clone());
    s.on_message(Incoming::Text(HELLO), 0).unwrap();
    let fill = encode_frame(KIND_SILENCE, 5, &960u32.to_le_bytes());
    s.on_message(Incoming::Binary(&fill), 0).unwrap();
    let back = encode_frame(KIND_TAKE_BACK, 0, &60u32.to_le_bytes());
    s.on_message(Incoming::Binary(&back), 0).unwrap();
    s.on_message(Incoming::Text(r#"{"type":"beat"}"#), 0)
        .unwrap();
    assert_eq!(shared.playout().frames(), 900);
    assert_eq!(shared.playout().ts_at(0), Some(5));
    let rate = r#"{"type":"audio","rate":44100}"#;
    s.on_message(Incoming::Text(rate), 0).unwrap();
    assert_eq!(shared.playout().rate(), 44_100);
    let bad = r#"{"type":"audio","rate":1}"#;
    assert_eq!(
        s.on_message(Incoming::Text(bad), 0).unwrap_err().code,
        CLOSE_BAD
    );
}

#[test]
fn an_access_unit_in_pieces_is_put_together_with_the_sound_between_them() {
    use sp_core::screen_share::{KIND_PART, MAX_FRAME_BYTES};
    let shared = Arc::new(ShareShared::default());
    let mut s = Session::new(shared.clone());
    s.on_message(Incoming::Text(HELLO), 0).unwrap();
    let mut send =
        |kind, ts, data: &[u8]| s.on_message(Incoming::Binary(&encode_frame(kind, ts, data)), 0);
    send(KIND_PART, 7, b"ab").unwrap();
    send(KIND_AUDIO, 1, &[0; 8]).unwrap();
    send(KIND_PART, 7, b"cd").unwrap();
    assert_eq!(shared.video().queued(), 0);
    assert_eq!(shared.playout().frames(), 2);
    send(KIND_VIDEO_KEY, 7, b"e").unwrap();
    send(KIND_VIDEO_DELTA, 8, b"f").unwrap();
    let units: Vec<_> = (0..2)
        .map(|_| shared.video().next_to_decode().unwrap().1)
        .map(|u| (u.key, u.ts_us, u.data))
        .collect();
    assert_eq!(
        units,
        vec![(true, 7, b"abcde".to_vec()), (false, 8, b"f".to_vec())]
    );
    // The whole unit is bound like one message.
    let half = vec![0; MAX_FRAME_BYTES / 2];
    send(KIND_PART, 9, &half).unwrap();
    send(KIND_PART, 9, &half).unwrap();
    assert_eq!(send(KIND_VIDEO_KEY, 9, b"x").unwrap_err().code, CLOSE_BAD);
}

/// #360 review 3: a name is 64 characters, up to 256 bytes.
#[test]
fn a_busy_reason_fits_a_close_frame_whatever_the_sharers_name() {
    let shared = Arc::new(ShareShared::default());
    let mut first = Session::new(shared.clone());
    let wide = HELLO.replace("Chrome Windows", &"\u{1f3a5}".repeat(100));
    first.on_message(Incoming::Text(&wide), 0).unwrap();
    let mut second = Session::new(shared);
    let e = second.on_message(Incoming::Text(HELLO), 0).unwrap_err();
    assert_eq!(e.code, CLOSE_BUSY);
    // 13 bytes and 27 whole characters of 4.
    assert_eq!(e.reason, format!("už zdieľa: {}", "\u{1f3a5}".repeat(27)));
}

#[test]
fn a_sound_break_is_counted_for_its_session() {
    let shared = Arc::new(ShareShared::default());
    let mut s = Session::new(shared.clone());
    s.on_message(Incoming::Text(HELLO), 0).unwrap();
    let sound_break = Incoming::Text(r#"{"type":"sound_break"}"#);
    for at in [1_000_000, 1_100_000, 1_300_000] {
        s.on_message(sound_break, at).unwrap();
    }
    s.on_message(Incoming::Text(r#"{"type":"beat"}"#), 0)
        .unwrap();
    let st = shared.status();
    assert_eq!((st.sound_breaks, st.sound_breaks_suppressed), (2, 1));
}
