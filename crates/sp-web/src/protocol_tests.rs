//! Tests of the page host's protocol (#415).

use super::*;

const PAGE: Page = Page { id: 7, run: 3 };

async fn from_host(bytes: &[u8]) -> Result<FromHost, WireError> {
    read_from_host(&mut &bytes[..]).await
}

#[tokio::test]
async fn a_command_comes_back_as_it_was_sent() {
    let all = [
        Command::Start {
            protocol: PROTOCOL,
            profile_dir: "/p".into(),
            log_dir: "/l".into(),
            reach: Reach {
                pages_port: None,
                own: vec!["10.77.9.21".parse().unwrap()],
            },
            proxy: 50_123,
            gpu: Gpu::Auto,
        },
        Command::Open {
            page: PAGE,
            url: "https://a.sk/ľ".into(),
            view: View {
                width: 1920,
                height: 700,
                zoom_percent: 100,
            },
            // The longest there is, of the longest characters.
            css: "\u{1f525}".repeat(8_000),
        },
        Command::SetCss {
            page: PAGE,
            css: "\"".repeat(8_000),
        },
        Command::Input {
            page: PAGE,
            input: Input::Text {
                text: "ľščťžýáíé".into(),
            },
        },
        Command::Quit,
    ];
    let mut wire = Vec::new();
    for c in &all {
        write(&mut wire, &c.frame().unwrap()).await.unwrap();
    }
    let mut from = &wire[..];
    for c in &all {
        assert_eq!(&read_command(&mut from).await.unwrap(), c);
    }
    assert!(matches!(read_command(&mut from).await, Err(WireError::End)));
}

#[tokio::test]
async fn an_event_and_a_sound_share_one_pipe() {
    let event = Event::Picture {
        page: PAGE,
        picture: Picture {
            set: 2,
            slot: 1,
            at_100ns: -5,
        },
    };
    let sound = Sound {
        page: PAGE,
        at_100ns: 123_456_789_012,
        samples: vec![0.5, -0.25, 1.0, 0.0],
    };
    let mut wire = event.frame().unwrap();
    wire.extend(sound.frame().unwrap());
    let mut from = &wire[..];
    assert_eq!(
        read_from_host(&mut from).await.unwrap(),
        FromHost::Event(event)
    );
    assert_eq!(
        read_from_host(&mut from).await.unwrap(),
        FromHost::Sound(sound)
    );
}

#[tokio::test]
async fn a_length_is_judged_before_the_body_is_read() {
    for (length, kind) in [
        (0, KIND_JSON),
        (MAX_JSON as u32 + 2, KIND_JSON),
        (MAX_BODY as u32 + 2, KIND_SOUND),
        (u32::MAX, KIND_SOUND),
    ] {
        let mut wire = length.to_le_bytes().to_vec();
        wire.push(kind);
        // No body follows: only a judged length gives "Bad", not "Io".
        let got = from_host(&wire).await;
        assert!(matches!(got, Err(WireError::Bad(_))), "{length}: {got:?}");
    }
    let mut largest = (MAX_JSON as u32 + 1).to_le_bytes().to_vec();
    largest.push(KIND_JSON);
    assert!(matches!(from_host(&largest).await, Err(WireError::Io(_))));
}

#[tokio::test]
async fn what_is_no_frame_is_refused() {
    let bad = |r: Result<FromHost, WireError>| matches!(r, Err(WireError::Bad(_)));
    assert!(bad(from_host(&frame(9, b"{}")).await));
    assert!(bad(from_host(&frame(KIND_JSON, b"{}")).await));
    for size in [
        0,
        SOUND_HEAD - 1,
        SOUND_HEAD,
        SOUND_HEAD + 4,
        SOUND_HEAD + 9,
    ] {
        let body = vec![0; size];
        assert!(bad(from_host(&frame(KIND_SOUND, &body)).await), "{size}");
    }
    let whole = Event::Alive.frame().unwrap();
    let cut = from_host(&whole[..whole.len() - 1]).await;
    assert!(matches!(cut, Err(WireError::Io(_))));
    let sound = frame(KIND_SOUND, &[0; SOUND_HEAD + 8]);
    assert!(from_host(&sound).await.is_ok());
    let got = read_command(&mut &sound[..]).await;
    assert!(matches!(got, Err(WireError::Bad(_))));
}

#[tokio::test]
async fn a_refused_message_never_quotes_an_address() {
    let body =
        br#"{"do":"open","page":{"id":1,"run":1},"url":"x","view":"https://a.sk/?pw=TAJNE"}"#;
    let e = read_command(&mut &frame(KIND_JSON, body)[..])
        .await
        .unwrap_err();
    assert!(!e.to_string().contains("TAJNE"), "{e}");
}

#[test]
fn a_sound_is_whole_and_bounded() {
    let sound = |n: usize| Sound {
        page: PAGE,
        at_100ns: 0,
        samples: vec![0.0; n],
    };
    for bad in [0, 1, 3, MAX_SOUND_FRAMES * 2 + 2] {
        assert!(sound(bad).frame().is_err(), "{bad}");
    }
    let largest = sound(MAX_SOUND_FRAMES * 2).frame().unwrap();
    assert_eq!(largest.len(), 5 + MAX_BODY);
}

#[test]
fn a_message_too_long_is_not_sent() {
    let text = |n| Event::Problem {
        text: "x".repeat(n),
    };
    assert!(text(MAX_JSON).frame().is_err());
    let around = text(0).frame().unwrap().len() - 5;
    let largest = text(MAX_JSON - around).frame().unwrap();
    assert_eq!(largest.len(), 5 + MAX_JSON);
    assert!(text(MAX_JSON - around + 1).frame().is_err());
}

#[test]
fn a_marked_text_always_fits() {
    let page = Page {
        id: i64::MIN,
        run: u64::MAX,
    };
    for letter in ["a", "\"", "\u{1}", "😀"] {
        let event = Event::marked(page, &letter.repeat(MAX_JSON));
        let frame = event.frame().unwrap();
        assert!(frame.len() > MAX_JSON - 300, "{letter:?}: {}", frame.len());
        assert!(matches!(event, Event::Marked { cut: true, .. }));
    }
    let short = Event::Marked {
        page,
        text: "ľ".into(),
        cut: false,
    };
    assert_eq!(Event::marked(page, "ľ"), short);
}

#[test]
fn a_broken_pipe_says_why() {
    assert_eq!(WireError::End.to_string(), "the pipe was closed");
    let bad = WireError::Bad("the kind 9".into());
    assert_eq!(bad.to_string(), "a wrong frame: the kind 9");
}

#[test]
fn an_input_stays_on_the_page() {
    let on = |x, y| Input::Click { x, y, count: 1 }.check(1920, 700);
    assert_eq!(on(0, 0), Ok(()));
    assert_eq!(on(1919, 699), Ok(()));
    for (x, y) in [(1920, 0), (0, 700), (-1, 0), (0, -1)] {
        assert_eq!(on(x, y), Err(InputError::Outside), "{x},{y}");
    }
    let scroll = Input::Scroll {
        x: 5000,
        y: 0,
        dx: 0,
        dy: 1,
    };
    assert_eq!(scroll.check(1920, 700), Err(InputError::Outside));
    let moved = Input::Move { x: 0, y: 700 };
    assert_eq!(moved.check(1920, 700), Err(InputError::Outside));
    for (x, on) in [(1919, Ok(())), (1920, Err(InputError::Outside))] {
        let press = Input::Press { x, y: 0, count: 1 };
        assert_eq!(press.check(1920, 700), on);
        assert_eq!(Input::Release { x, y: 0 }.check(1920, 700), on);
    }
    let text = |n| {
        Input::Text {
            text: "ľ".repeat(n),
        }
        .check(2, 2)
    };
    assert_eq!(text(0), Err(InputError::Text));
    assert_eq!(text(MAX_TEXT), Ok(()));
    assert_eq!(text(MAX_TEXT + 1), Err(InputError::Text));
    assert_eq!(Input::Back.check(2, 2), Ok(()));
}

#[test]
fn a_letter_is_a_key_and_any_other_text_is_finished_text() {
    let key = |code, unit: char, shift| {
        Some(Stroke {
            code,
            character: Some(unit as u16),
            shift,
        })
    };
    assert_eq!(stroke("f"), key(0x46, 'f', false));
    assert_eq!(stroke("F"), key(0x46, 'F', true));
    assert_eq!(stroke("0"), key(0x30, '0', false));
    for text in ["", "fk", "ľ", ".", "😀"] {
        assert_eq!(stroke(text), None, "{text}");
    }
    let space = Key::Space.stroke();
    assert_eq!(Some(space), key(0x20, ' ', false));
    let left = Key::Left.stroke();
    assert_eq!((left.code, left.character), (0x25, None));
}

#[test]
fn an_input_reads_as_the_dashboard_sends_it() {
    let read = |t: &str| serde_json::from_str::<Input>(t);
    let clicks = |count| Input::Click { x: 1, y: 2, count };
    let double = read(r#"{"type":"click","x":1,"y":2,"count":2}"#).unwrap();
    assert_eq!(double, clicks(2));
    let single = read(r#"{"type":"click","x":1,"y":2}"#).unwrap();
    assert_eq!(single, clicks(1));
    let row = [0, 1, 3, 4].map(|n| clicks(n).check(9, 9));
    let no = Err(InputError::Clicks);
    assert_eq!(row, [no, Ok(()), Ok(()), no]);
    let press = |count| Input::Press { x: 1, y: 2, count };
    assert_eq!(read(r#"{"type":"press","x":1,"y":2}"#).unwrap(), press(1));
    let row = [0, 1, 3, 4].map(|n| press(n).check(9, 9));
    assert_eq!(row, [no, Ok(()), Ok(()), no]);
    let up = read(r#"{"type":"release","x":1,"y":2}"#).unwrap();
    assert_eq!(up, Input::Release { x: 1, y: 2 });
    assert_eq!(
        read(r#"{"type":"scroll","x":1,"y":2,"dy":-120}"#).unwrap(),
        Input::Scroll {
            x: 1,
            y: 2,
            dx: 0,
            dy: -120
        }
    );
    let key = read(r#"{"type":"key","key":"page_down"}"#).unwrap();
    assert_eq!(key, Input::Key { key: Key::PageDown });
    assert_eq!(read(r#"{"type":"back"}"#).unwrap(), Input::Back);
    assert!(read(r#"{"type":"key","key":"f12"}"#).is_err());
    assert!(read(r#"{"type":"click","x":1,"y":2,"button":"right"}"#).is_err());
}

#[test]
fn the_keys_have_windows_codes() {
    let codes = [
        (Key::Backspace, 8),
        (Key::Tab, 9),
        (Key::Enter, 13),
        (Key::Escape, 27),
        (Key::Space, 32),
        (Key::PageUp, 33),
        (Key::PageDown, 34),
        (Key::End, 35),
        (Key::Home, 36),
        (Key::Left, 37),
        (Key::Up, 38),
        (Key::Right, 39),
        (Key::Down, 40),
        (Key::Delete, 46),
    ];
    for (key, code) in codes {
        assert_eq!(key.code(), code, "{key:?}");
    }
    assert_eq!(Key::Enter.character(), Some(13));
    assert_eq!(Key::Space.character(), Some(32));
    assert_eq!(Key::Left.character(), None);
}
