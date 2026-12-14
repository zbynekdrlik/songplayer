//! #355: the push body is parsed strictly; every refusal names where.

use sp_core::audio_fx::{BandKind, EqBand};

use super::{MAX_BODY, MAX_PLAYLISTS, PushBody, PushedPlaylist, parse};

fn entry(name: &str, id: Option<&str>, gain: f64) -> PushedPlaylist {
    PushedPlaylist {
        youtube_playlist_id: id.map(str::to_string),
        name: name.to_string(),
        audio_gain_db: gain,
        audio_eq: vec![EqBand {
            kind: BandKind::HighPass,
            freq_hz: 80.0,
            gain_db: 0.0,
            q: 0.707,
            enabled: true,
        }],
    }
}

fn body_of(node: &str, playlists: &[PushedPlaylist]) -> Vec<u8> {
    serde_json::to_vec(&PushBody {
        node,
        presentation_gain_db: 0.0,
        playlists,
    })
    .unwrap()
}

/// #389 review: the pushing node's global presentation gain travels in the
/// body; a node from before it sends none (0 dB); one past the volume's
/// limits refuses the push.
#[test]
fn the_pushing_nodes_presentation_gain_travels_and_is_checked() {
    let sent = [entry("fotky", None, -2.0)];
    let with = |g: f64| {
        serde_json::to_vec(&PushBody {
            node: "pp",
            presentation_gain_db: g,
            playlists: &sent,
        })
        .unwrap()
    };
    let field = |body: &[u8]| String::from_utf8_lossy(body).contains("presentation_gain_db");
    assert!(field(&with(-6.0)), "sent when set");
    assert!(
        !field(&with(0.0)),
        "left out at 0 dB: an older, strict SNV still takes the push"
    );
    let push = parse(&with(-6.0)).unwrap();
    assert_eq!(
        (push.presentation_gain_db, push.playlists),
        (-6.0, sent.to_vec())
    );
    assert_eq!(parse(&with(12.0)).unwrap().presentation_gain_db, 12.0);
    assert_eq!(parse(&with(-30.0)).unwrap().presentation_gain_db, -30.0);
    let older = parse(br#"{"node":"pp","playlists":[]}"#).unwrap();
    assert_eq!(older.presentation_gain_db, 0.0, "a node from before it");
    for g in [-30.5, 12.5] {
        assert_eq!(
            parse(&with(g)),
            Err("presentation_gain_db must be a number of dB from -30 to 12".to_string()),
            "{g}"
        );
    }
}

#[test]
fn a_body_the_sender_writes_reads_back() {
    let sent = [
        entry("ytfast", Some("PLfast01"), -3.0),
        entry("ytlive", None, 1.5),
    ];
    let push = parse(&body_of("pp", &sent)).unwrap();
    assert_eq!(push.node, "pp");
    assert_eq!(push.playlists, sent.to_vec());
    assert_eq!(push.playlists[0].fx().gain_db, -3.0);
    assert!(
        parse(br#"{"node":"pp","playlists":[]}"#)
            .unwrap()
            .playlists
            .is_empty()
    );
}

#[test]
fn a_body_that_does_not_read_names_only_line_and_column() {
    let err = parse(b"{\"node\":\"pp\",\"secret-ish\":1}").unwrap_err();
    assert!(
        err.starts_with("push body does not read (line 1 column"),
        "{err}"
    );
    assert!(!err.contains("secret-ish"), "{err}");
    assert!(parse(b"not json").is_err());
}

#[test]
fn an_entry_is_refused_by_its_index() {
    let bad = br#"{"node":"pp","playlists":[
        {"youtube_playlist_id":null,"name":"a","audio_gain_db":0,"audio_eq":[]},
        {"youtube_playlist_id":null,"name":"b","audio_gain_db":0,"audio_eq":[],"extra":1}]}"#;
    let err = parse(bad).unwrap_err();
    assert!(err.starts_with("playlists[1] does not read (line"), "{err}");
    assert!(!err.contains("extra"), "{err}");
}

#[test]
fn every_limit_is_checked() {
    let one = |p: PushedPlaylist| parse(&body_of("pp", &[p])).unwrap_err();
    assert_eq!(
        one(entry("a", None, 99.0)),
        format!(
            "playlists[0]: {}",
            sp_core::audio_fx::validate(&entry("a", None, 99.0).fx()).unwrap_err()
        )
    );
    let name_err = "playlists[0]: name must be 1-200 characters, no control character";
    assert_eq!(one(entry(" ", None, 0.0)), name_err);
    assert_eq!(one(entry(&"x".repeat(201), None, 0.0)), name_err);
    assert_eq!(one(entry("a\nb", None, 0.0)), name_err);
    assert!(parse(&body_of("pp", &[entry(&"x".repeat(200), None, 0.0)])).is_ok());
    assert_eq!(
        one(entry("a", Some("PL x"), 0.0)),
        "playlists[0]: youtube_playlist_id is not a playlist id"
    );
    assert_eq!(
        parse(&body_of("PP!", &[])).unwrap_err(),
        "node must be 1-32 of a-z, 0-9 and -"
    );
    let many: Vec<PushedPlaylist> = (0..=MAX_PLAYLISTS)
        .map(|i| entry(&format!("p{i}"), None, 0.0))
        .collect();
    assert_eq!(
        parse(&body_of("pp", &many)).unwrap_err(),
        "more than 256 playlists"
    );
    assert!(parse(&body_of("pp", &many[..MAX_PLAYLISTS])).is_ok());
    let big = vec![b' '; MAX_BODY + 1];
    assert_eq!(parse(&big).unwrap_err(), "the body is over 262144 bytes");
}

/// The body is never read through `serde_json::Value` (`rust-workspace.md`):
/// a `$serde_json::private::RawValue` key in an entry is just an unknown
/// field, refused. Since serde_json 1.0.157 (RUSTSEC-2026-0649) the crafted
/// key is refused already where the body's `RawValue` list is read, so the
/// whole body does not read; before it, the entry's own read refused it.
/// Either way it never reaches a playlist.
#[test]
fn a_raw_value_key_is_an_unknown_field() {
    let crafted = br#"{"node":"pp","playlists":[{"$serde_json::private::RawValue":"[[[[1]]]]"}]}"#;
    let err = parse(crafted).unwrap_err();
    assert!(err.starts_with("push body does not read"), "{err}");
}

/// A body of exactly the bound is taken; one byte more is refused.
#[test]
fn a_body_of_exactly_the_bound_is_taken() {
    let mut body = br#"{"node":"pp","playlists":[]}"#.to_vec();
    body.resize(MAX_BODY, b' ');
    assert!(parse(&body).is_ok());
    body.push(b' ');
    assert!(parse(&body).is_err());
}
