use super::{
    AUDIO_FRAME_BYTES, FrameError, HEADER_LEN, Hello, HelloError, KIND_AUDIO, KIND_VIDEO_DELTA,
    KIND_VIDEO_KEY, MAX_FRAME_BYTES, MAX_NAME_CHARS, SOUND_NOTE_SK, STATE_BUFFERING, STATE_IDLE,
    STATE_PLAYING, STATE_REFILLING, ShareFrame, ShareStatus, cut_back_label_sk, cut_back_target,
    encode_frame, insecure_sk, parse_frame, parse_hello, pcm_s16_to_f32, program_line_sk,
    remember_back, state_sk, status_line_sk, underruns_sk,
};

#[test]
fn a_frame_round_trips_through_its_encoding() {
    let key = encode_frame(KIND_VIDEO_KEY, -7, b"\x00\x00\x00\x01e");
    assert_eq!(key.len(), HEADER_LEN + 5);
    assert_eq!(
        parse_frame(&key),
        Ok(ShareFrame::Video {
            key: true,
            ts_us: -7,
            data: b"\x00\x00\x00\x01e",
        })
    );
    let delta = encode_frame(KIND_VIDEO_DELTA, 1_700_000_000_123_456, b"A");
    assert_eq!(
        parse_frame(&delta),
        Ok(ShareFrame::Video {
            key: false,
            ts_us: 1_700_000_000_123_456,
            data: b"A",
        })
    );
    let pcm = [1u8, 0, 2, 0, 3, 0, 4, 0];
    let audio = encode_frame(KIND_AUDIO, 42, &pcm);
    assert_eq!(
        parse_frame(&audio),
        Ok(ShareFrame::Audio {
            ts_us: 42,
            pcm: &pcm,
        })
    );
}

#[test]
fn the_stamp_is_little_endian_after_the_kind_byte() {
    let f = encode_frame(KIND_AUDIO, 0x0102_0304_0506_0708, &[0; 4]);
    assert_eq!(&f[..HEADER_LEN], &[3, 8, 7, 6, 5, 4, 3, 2, 1]);
}

#[test]
fn bad_frames_are_refused_with_their_reason() {
    assert_eq!(parse_frame(&[1, 0, 0]), Err(FrameError::Short(3)));
    assert_eq!(parse_frame(&[0u8; 8]), Err(FrameError::Short(8)));
    // Exactly the header: no payload.
    assert_eq!(parse_frame(&[1u8; 9]), Err(FrameError::Empty));
    assert_eq!(
        parse_frame(&encode_frame(7, 0, b"x")),
        Err(FrameError::Kind(7))
    );
    assert_eq!(
        parse_frame(&encode_frame(0, 0, b"x")),
        Err(FrameError::Kind(0))
    );
    assert_eq!(
        parse_frame(&encode_frame(KIND_AUDIO, 0, &[0; 6])),
        Err(FrameError::AudioLen(6))
    );
    assert!(parse_frame(&encode_frame(KIND_AUDIO, 0, &[0; AUDIO_FRAME_BYTES])).is_ok());
    let big = vec![KIND_VIDEO_KEY; MAX_FRAME_BYTES + 1];
    assert_eq!(
        parse_frame(&big),
        Err(FrameError::TooLarge(MAX_FRAME_BYTES + 1))
    );
    let at_limit = vec![KIND_VIDEO_KEY; MAX_FRAME_BYTES];
    assert!(parse_frame(&at_limit).is_ok());
    for e in [
        FrameError::Short(3),
        FrameError::Kind(9),
        FrameError::Empty,
        FrameError::AudioLen(5),
        FrameError::TooLarge(7),
    ] {
        assert!(!e.to_string().is_empty());
    }
    assert!(FrameError::Kind(9).to_string().contains('9'));
}

#[test]
fn pcm_is_read_as_signed_little_endian() {
    let mut out = vec![0.5];
    pcm_s16_to_f32(&[0x00, 0x80, 0xff, 0x7f, 0x00, 0x40, 0x00, 0x00], &mut out);
    assert_eq!(out, vec![0.5, -1.0, 32_767.0 / 32_768.0, 0.5, 0.0]);
}

fn hello(json: &str) -> Result<Hello, HelloError> {
    parse_hello(json)
}

#[test]
fn a_hello_is_parsed_and_its_name_trimmed() {
    let h = hello(
        r#"{"type":"hello","name":"  Chrome Windows  ","video":{"codec":"avc1.42E028","width":1920,"height":1080},"audio":{"rate":48000,"channels":2}}"#,
    )
    .unwrap();
    assert_eq!(h.name, "Chrome Windows");
    assert_eq!(h.video.width, 1920);
    assert_eq!(h.audio.unwrap().rate, 48_000);
    let no_audio = hello(
        r#"{"type":"hello","video":{"codec":"avc1.4D401F","width":2,"height":4096},"audio":null}"#,
    )
    .unwrap();
    assert_eq!(no_audio.audio, None);
    assert_eq!(no_audio.name, "");
    let long = format!(
        r#"{{"type":"hello","name":"{}","video":{{"codec":"avc1.42E028","width":640,"height":360}}}}"#,
        "é".repeat(100)
    );
    assert_eq!(hello(&long).unwrap().name.chars().count(), MAX_NAME_CHARS);
}

#[test]
fn a_bad_hello_is_refused() {
    let v = |w: u32, h: u32| {
        format!(r#"{{"type":"hello","video":{{"codec":"avc1.42E028","width":{w},"height":{h}}}}}"#)
    };
    assert!(matches!(hello("nope"), Err(HelloError::Json(_))));
    assert_eq!(
        hello(r#"{"type":"bye","video":{"codec":"avc1.42E028","width":2,"height":2}}"#),
        Err(HelloError::Kind("bye".into()))
    );
    assert_eq!(
        hello(r#"{"type":"hello","video":{"codec":"vp8","width":2,"height":2}}"#),
        Err(HelloError::Codec("vp8".into()))
    );
    assert_eq!(hello(&v(0, 2)), Err(HelloError::Size(0, 2)));
    assert_eq!(hello(&v(3, 2)), Err(HelloError::Size(3, 2)));
    assert_eq!(hello(&v(2, 4098)), Err(HelloError::Size(2, 4098)));
    assert_eq!(hello(&v(2, 1)), Err(HelloError::Size(2, 1)));
    assert!(hello(&v(4096, 2)).is_ok());
    let a = |rate: u32, ch: u32| {
        format!(
            r#"{{"type":"hello","video":{{"codec":"avc1.42E028","width":2,"height":2}},"audio":{{"rate":{rate},"channels":{ch}}}}}"#
        )
    };
    assert_eq!(hello(&a(7_999, 2)), Err(HelloError::Rate(7_999)));
    assert_eq!(hello(&a(192_001, 2)), Err(HelloError::Rate(192_001)));
    assert!(hello(&a(8_000, 2)).is_ok());
    assert!(hello(&a(192_000, 2)).is_ok());
    assert_eq!(hello(&a(48_000, 1)), Err(HelloError::Channels(1)));
    for e in [
        HelloError::Json("x".into()),
        HelloError::Kind("k".into()),
        HelloError::Codec("c".into()),
        HelloError::Size(1, 2),
        HelloError::Rate(3),
        HelloError::Channels(4),
    ] {
        assert!(!e.to_string().is_empty());
    }
}

#[test]
fn the_states_read_in_slovak() {
    assert_eq!(state_sk(STATE_IDLE), "Nikto nezdieľa");
    assert_eq!(state_sk(STATE_BUFFERING), "Napĺňa sa zásobník");
    assert_eq!(state_sk(STATE_PLAYING), "Zdieľa sa");
    assert_eq!(state_sk(STATE_REFILLING), "Výpadok siete — čaká na dáta");
    assert_eq!(state_sk("?"), "Nikto nezdieľa");
}

#[test]
fn underruns_are_counted_in_slovak() {
    assert_eq!(underruns_sk(0), "0 výpadkov");
    assert_eq!(underruns_sk(1), "1 výpadok");
    assert_eq!(underruns_sk(2), "2 výpadky");
    assert_eq!(underruns_sk(4), "4 výpadky");
    assert_eq!(underruns_sk(5), "5 výpadkov");
}

#[test]
fn the_status_line_names_the_buffer_only_with_sound() {
    let idle = ShareStatus::default();
    assert_eq!(status_line_sk(&idle), "Nikto nezdieľa");
    assert!(!idle.is_source());
    let playing = ShareStatus {
        state: STATE_PLAYING.into(),
        connected: true,
        has_audio: true,
        buffer_ms: 411.6,
        underruns: 1,
        ..ShareStatus::default()
    };
    assert!(playing.is_source());
    assert_eq!(
        status_line_sk(&playing),
        "Zdieľa sa · zásobník 412 ms · 1 výpadok"
    );
    let window = ShareStatus {
        has_audio: false,
        ..playing
    };
    assert_eq!(status_line_sk(&window), "Zdieľa sa · bez zvuku · 1 výpadok");
}

#[test]
fn a_silence_fill_and_its_take_back_carry_a_frame_count() {
    use super::{KIND_SILENCE, KIND_TAKE_BACK, MAX_FILL_FRAMES};
    let n = |v: u32| v.to_le_bytes();
    assert_eq!(
        parse_frame(&encode_frame(KIND_SILENCE, 7, &n(9_600))),
        Ok(ShareFrame::Silence {
            ts_us: 7,
            frames: 9_600
        })
    );
    assert_eq!(
        parse_frame(&encode_frame(KIND_TAKE_BACK, 7, &n(MAX_FILL_FRAMES))),
        Ok(ShareFrame::TakeBack {
            frames: MAX_FILL_FRAMES
        })
    );
    for kind in [KIND_SILENCE, KIND_TAKE_BACK] {
        for bad in [&n(0)[..], &n(MAX_FILL_FRAMES + 1)[..], &[1, 0, 0][..]] {
            assert_eq!(
                parse_frame(&encode_frame(kind, 0, bad)),
                Err(FrameError::Fill)
            );
        }
    }
    assert_eq!(
        parse_frame(&encode_frame(super::KIND_PART, 0, b"ab")),
        Ok(ShareFrame::Part { data: b"ab" })
    );
    assert!(FrameError::Fill.to_string().contains("silence"));
}

#[test]
fn a_text_after_the_hello_is_a_rate_or_a_sign_of_life() {
    use super::{Control, parse_control};
    let rate = |r: u32| parse_control(&format!(r#"{{"type":"audio","rate":{r}}}"#));
    assert_eq!(rate(44_100), Ok(Control::AudioRate(44_100)));
    assert_eq!(rate(8_000), Ok(Control::AudioRate(8_000)));
    assert_eq!(rate(192_000), Ok(Control::AudioRate(192_000)));
    assert_eq!(rate(7_999), Err(HelloError::Rate(7_999)));
    assert_eq!(
        parse_control(r#"{"type":"audio"}"#),
        Err(HelloError::Rate(0))
    );
    assert_eq!(parse_control(r#"{"type":"beat"}"#), Ok(Control::Alive));
    assert_eq!(parse_control("nonsense"), Ok(Control::Alive));
    let sound_break = parse_control(r#"{"type":"sound_break"}"#);
    assert_eq!(sound_break, Ok(Control::SoundBreak));
}

#[test]
fn only_a_page_of_the_called_host_may_open_the_socket() {
    use super::origin_allowed;
    let ok = |o: &str, h: &str| origin_allowed(Some(o), Some(h));
    assert!(ok("https://spsnv.newlevel.media", "spsnv.newlevel.media"));
    assert!(ok(
        "https://SPSNV.newlevel.media",
        "spsnv.newlevel.media:443"
    ));
    assert!(ok("http://sp.local", "sp.local:80"));
    assert!(ok("http://localhost:8920", "localhost:8920"));
    assert!(
        origin_allowed(None, Some("localhost:8920")),
        "no browser page"
    );
    assert!(!ok("https://evil.example", "spsnv.newlevel.media"));
    assert!(!ok(
        "https://spsnv.newlevel.media.evil.example",
        "spsnv.newlevel.media"
    ));
    assert!(!ok("http://localhost:3000", "localhost:8920"));
    assert!(!ok("http://sp.local:443", "sp.local"));
    assert!(!ok("null", "spsnv.newlevel.media"));
    assert!(!ok("", ""));
    assert!(!ok("https://", ""));
    assert!(!ok("file://a", "a"));
    assert!(!origin_allowed(Some("https://a"), None));
}

/// #360 review: the codec went into the log as long as the client sent it.
#[test]
fn a_codec_is_avc1_and_six_hex_digits() {
    for (codec, ok) in [
        ("avc1.42E028", true),
        ("avc1.64001f", true),
        ("avc1.42E02", false),
        ("avc1.42E0280", false),
        ("avc1.42E02g", false),
        ("avc3.42E028", false),
    ] {
        let text =
            format!(r#"{{"type":"hello","video":{{"codec":"{codec}","width":2,"height":2}}}}"#);
        assert_eq!(parse_hello(&text).is_ok(), ok, "{codec}");
    }
}

#[test]
fn a_clients_text_is_one_bounded_line() {
    assert_eq!(super::one_line("a\nb\u{17e}c", 4), "a b\u{17e}");
    assert_eq!(super::one_line("ab", 4), "ab");
    let name =
        r#"{"type":"hello","name":" a\nb ","video":{"codec":"avc1.42E028","width":2,"height":2}}"#;
    assert_eq!(parse_hello(name).unwrap().name, "a b");
}

#[test]
fn a_close_reason_is_cut_between_two_characters() {
    use super::close_reason;
    assert_eq!(close_reason("a\nb"), "a b");
    assert_eq!(close_reason(&"x".repeat(123)), "x".repeat(123));
    assert_eq!(close_reason(&"x".repeat(124)), "x".repeat(123));
    assert_eq!(close_reason(&"\u{17e}".repeat(90)), "\u{17e}".repeat(61));
}

#[test]
fn the_status_line_counts_the_sharers_own_breaks() {
    let s = ShareStatus {
        state: STATE_PLAYING.into(),
        connected: true,
        underruns: 1,
        sound_breaks: 2,
        ..ShareStatus::default()
    };
    assert!(status_line_sk(&s).ends_with(" · 3 výpadky"));
}

#[test]
fn the_page_remembers_the_last_source_that_was_not_the_share() {
    assert_eq!(remember_back(None, Some(4)), Some(4));
    assert_eq!(remember_back(Some(4), Some(7)), Some(7));
    assert_eq!(remember_back(Some(4), Some(-3)), Some(4));
    assert_eq!(remember_back(Some(4), None), Some(4));
    assert_eq!(remember_back(None, Some(-3)), None);
    // The NDI input and Blank are sources to go back to.
    assert_eq!(remember_back(Some(4), Some(-1)), Some(-1));
    assert_eq!(remember_back(Some(4), Some(-2)), Some(-2));
}

#[test]
fn back_cuts_to_the_remembered_source_else_blank() {
    assert_eq!(cut_back_target(Some(4)), 4);
    assert_eq!(cut_back_target(Some(-1)), -1);
    assert_eq!(cut_back_target(None), -2);
    assert_eq!(cut_back_target(Some(-3)), -2);
}

#[test]
fn the_program_line_and_the_back_label() {
    assert_eq!(program_line_sk(Some(-3)), "● Zdieľanie NB je na programe");
    assert_eq!(
        program_line_sk(Some(4)),
        "○ Zdieľanie NB nie je na programe"
    );
    assert_eq!(program_line_sk(None), "○ Zdieľanie NB nie je na programe");
    assert_eq!(cut_back_label_sk("ytslow"), "Späť na program: ytslow");
}

#[test]
fn the_sound_note_names_the_jack_and_full_volume() {
    assert!(SOUND_NOTE_SK.contains("jack"));
    assert!(SOUND_NOTE_SK.contains("100 %"));
    assert!(SOUND_NOTE_SK.contains("celej obrazovke"));
}

/// #404: the page names this node's own https address, never another's.
#[test]
fn the_insecure_text_names_the_nodes_own_https_address() {
    assert_eq!(
        insecure_sk(Some("sppp.example.org")),
        "Zdieľanie funguje len cez https adresu (sppp.example.org) — na http adrese ho prehliadač nepovolí."
    );
    assert_eq!(
        insecure_sk(None),
        "Zdieľanie funguje len cez https adresu — na http adrese ho prehliadač nepovolí."
    );
}
