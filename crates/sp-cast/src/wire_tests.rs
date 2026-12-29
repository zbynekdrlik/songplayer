use super::*;
use sp_core::screen_share::{ShareFrame, parse_control, parse_frame, parse_hello};

/// As Windows' source delivers a key unit: delimiter, SPS, PPS, IDR.
const KEY: &[u8] = &[
    0, 0, 0, 1, 9, 0xf0, 0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x28, 0xd9, 0, 0, 0, 1, 0x68, 0xcb, 0x83, 0,
    0, 1, 0x65, 0x88, 0x84,
];
const DELTA: &[u8] = &[0, 0, 0, 1, 9, 0xf0, 0, 0, 0, 1, 0x41, 0x9a, 0x05];

fn cast(audio_rate: Option<u32>) -> Cast {
    Cast::new(Stream {
        name: "Notebook".into(),
        width: 1920,
        height: 1080,
        audio_rate,
    })
}

#[test]
fn nal_units_are_split_at_both_start_codes() {
    let units: Vec<&[u8]> = nal_units(KEY).collect();
    assert_eq!(
        units,
        [
            &[9, 0xf0][..],
            &[0x67, 0x42, 0xc0, 0x28, 0xd9],
            &[0x68, 0xcb, 0x83],
            &[0x65, 0x88, 0x84]
        ]
    );
    assert_eq!(nal_units(&[1, 2, 3]).count(), 0);
    assert_eq!(nal_units(&[0, 0, 1, 0, 0, 1]).count(), 0);
}

#[test]
fn a_key_unit_is_told_by_its_idr_picture() {
    assert!(is_key(KEY));
    assert!(!is_key(DELTA));
}

#[test]
fn the_codec_stands_in_the_parameter_set() {
    assert_eq!(codec(KEY).as_deref(), Some("avc1.42C028"));
    assert_eq!(codec(DELTA), None);
    assert_eq!(codec(&[0, 0, 1, 0x67, 0x42, 0xc0]), None);
}

#[test]
fn the_first_key_unit_opens_the_session() {
    let mut c = cast(Some(48_000));
    assert_eq!(c.audio(1, &[1, 0, 1, 0]), None);
    assert_eq!(c.video(2, DELTA), []);
    let out = c.video(33_000, KEY);
    let [Out::Text(hello), Out::Binary(frame)] = &out[..] else {
        panic!("{out:?}");
    };
    let hello = parse_hello(hello).unwrap();
    assert_eq!(hello.name, "Notebook");
    assert_eq!(hello.video.codec, "avc1.42C028");
    assert_eq!((hello.video.width, hello.video.height), (1920, 1080));
    assert_eq!(hello.audio.unwrap().rate, 48_000);
    assert_eq!(
        parse_frame(frame),
        Ok(ShareFrame::Video {
            key: true,
            ts_us: 33_000,
            data: KEY
        })
    );
    let next = c.video(66_000, DELTA);
    let [Out::Binary(frame)] = &next[..] else {
        panic!("{next:?}");
    };
    assert_eq!(
        parse_frame(frame),
        Ok(ShareFrame::Video {
            key: false,
            ts_us: 66_000,
            data: DELTA
        })
    );
    let Some(Out::Binary(sound)) = c.audio(70_000, &[1, 0, 2, 0]) else {
        panic!("no sound");
    };
    assert_eq!(
        parse_frame(&sound),
        Ok(ShareFrame::Audio {
            ts_us: 70_000,
            pcm: &[1, 0, 2, 0]
        })
    );
    assert_eq!(c.audio(70_000, &[]), None);
}

#[test]
fn a_key_unit_without_parameters_does_not_open_it() {
    let mut c = cast(None);
    assert_eq!(c.video(0, &[0, 0, 1, 0x65, 0x88]), []);
    assert_eq!(c.video(1, KEY).len(), 2);
}

#[test]
fn a_cast_without_sound_says_so_and_sends_none() {
    let mut c = cast(None);
    let Out::Text(hello) = c.video(0, KEY).remove(0) else {
        panic!("no hello");
    };
    assert_eq!(parse_hello(&hello).unwrap().audio, None);
    assert_eq!(c.audio(1, &[1, 0, 1, 0]), None);
}

#[test]
fn the_heartbeat_is_only_a_sign_of_life() {
    let Out::Text(text) = heartbeat() else {
        panic!("not a text");
    };
    assert_eq!(
        parse_control(&text),
        Ok(sp_core::screen_share::Control::Alive)
    );
}
