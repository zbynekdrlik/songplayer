//! #410: the controller socket's frames, its send rule, its caches and its
//! seats, then the socket itself through the real router.

use std::time::{Duration, Instant};

use futures::StreamExt;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use super::{
    CONTROL_VERSION, ControlOnAir, ControlRefused, Gate, MAX_CLIENTS, REFUSED_EVERY, Seats,
    TitleCache, frame, refused_due,
};
use crate::api::routes::tests::{app, test_state};
use crate::playback::program_bus::{ProgramBus, ProgramStatus};
use crate::playback::program_switch::{PLAYLIST_INACTIVE, RefusedSource};
use crate::playback::program_transition::{SpecSource, TransitionSpec};

const BOUND: Duration = Duration::from_secs(10);

/// The bus's state with `source` on program, a transition running or not.
fn program(source: Option<i64>, fading: bool) -> ProgramStatus {
    let bus = ProgramBus::new();
    if fading {
        bus.set_transition(TransitionSpec::fade(300, SpecSource::Setting));
        bus.cut(source.expect("a source"), 1, None);
    } else if let Some(source) = source {
        bus.select_initial(source, None);
    }
    bus.status()
}

#[test]
fn a_frame_names_every_fact() {
    let refused = [RefusedSource {
        source: 7,
        reason: PLAYLIST_INACTIVE,
    }];
    let mut status = program(Some(1303), true);
    status.sound_source = Some(7);
    status.sound_held = true;
    let f = frame(
        &status,
        Some(&refused),
        Some((1303, 879)),
        Some("O Come All Ye Faithful"),
    );
    assert_eq!(f.kind, "program");
    assert_eq!(f.v, CONTROL_VERSION);
    assert_eq!((f.source, f.fading), (Some(1303), true));
    assert_eq!((f.sound_source, f.sound_held), (Some(7), true));
    assert_eq!(
        f.cut_refused,
        Some(vec![ControlRefused {
            source: 7,
            reason: PLAYLIST_INACTIVE,
        }])
    );
    assert_eq!(
        f.on_air,
        Some(ControlOnAir {
            playlist_id: 1303,
            video_id: 879,
            title: Some("O Come All Ye Faithful".to_string()),
        })
    );
    let json = serde_json::to_value(&f).unwrap();
    assert_eq!(json["type"], "program");
    assert_eq!(json["v"], 1);
    assert_eq!(json["cut_refused"][0]["reason"], "playlist_inactive");
    assert_eq!(json["on_air"]["video_id"], 879);
    // Exactly the contract's fields (`docs/control-api.md`): no field a
    // controller would read a promise into that the server does not keep.
    let mut keys: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "cut_refused",
            "fading",
            "on_air",
            "sound_held",
            "sound_source",
            "source",
            "type",
            "v"
        ]
    );
}

#[test]
fn a_frame_with_nothing_known_says_so() {
    let f = frame(&program(None, false), None, None, Some("ignored"));
    let json = serde_json::to_value(&f).unwrap();
    assert_eq!(json["source"], serde_json::Value::Null);
    assert_eq!(json["cut_refused"], serde_json::Value::Null);
    assert_eq!(json["on_air"], serde_json::Value::Null);
    assert!(!f.fading);
    // An item with no title read.
    assert_eq!(
        frame(&program(Some(1), false), Some(&[]), Some((1, 2)), None).on_air,
        Some(ControlOnAir {
            playlist_id: 1,
            video_id: 2,
            title: None,
        })
    );
}

#[test]
fn only_a_changed_frame_is_sent() {
    let mut gate = Gate::default();
    let a = frame(&program(Some(1), false), Some(&[]), None, None);
    assert_eq!(gate.next(a.clone()), Some(a.clone()));
    assert_eq!(gate.next(a.clone()), None);
    let fading = frame(&program(Some(1), true), Some(&[]), None, None);
    assert_eq!(gate.next(fading.clone()), Some(fading.clone()));
    // Back to a frame sent before, but not the last one: sent again.
    assert_eq!(gate.next(a.clone()), Some(a));
}

#[test]
fn a_title_is_read_once_per_video() {
    let mut titles = TitleCache::default();
    assert!(!titles.needs_read(None));
    assert!(titles.needs_read(Some(5)));
    titles.store(Some(5), Some("Five".to_string()));
    assert!(!titles.needs_read(Some(5)));
    assert_eq!(titles.title(), Some("Five"));
    assert!(titles.needs_read(Some(6)));
    assert!(titles.needs_read(None));
    titles.store(None, None);
    assert_eq!(titles.title(), None);
}

#[test]
fn the_refused_cuts_are_read_every_two_seconds() {
    let t0 = Instant::now();
    assert!(refused_due(None, t0));
    assert!(!refused_due(Some(t0), t0));
    let just_before = t0 + REFUSED_EVERY - Duration::from_millis(1);
    assert!(!refused_due(Some(t0), just_before));
    assert!(refused_due(Some(t0), t0 + REFUSED_EVERY));
    assert_eq!(REFUSED_EVERY, Duration::from_secs(2));
}

#[test]
fn seats_run_out_at_their_number_and_come_back_when_dropped() {
    let seats = Seats::new(2);
    let a = seats.take().expect("first");
    let b = seats.take().expect("second");
    assert_eq!(seats.taken(), 2);
    assert!(seats.take().is_none());
    assert_eq!(seats.taken(), 2);
    drop(a);
    assert_eq!(seats.taken(), 1);
    let c = seats.take().expect("a freed seat");
    assert!(seats.take().is_none());
    drop((b, c));
    assert_eq!(seats.taken(), 0);
    assert_eq!(MAX_CLIENTS, 16);
}

async fn add_playlist(pool: &sqlx::SqlitePool, name: &str) -> i64 {
    sqlx::query("INSERT INTO playlists (name, youtube_url, ndi_output_name) VALUES (?, ?, ?)")
        .bind(name)
        .bind(format!("https://youtube.com/playlist?list={name}"))
        .bind(format!("SP-{name}"))
        .execute(pool)
        .await
        .unwrap()
        .last_insert_rowid()
}

/// A cut through the real route.
async fn cut(state: crate::AppState, source: i64) -> axum::http::StatusCode {
    use tower::ServiceExt;
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/api/v1/program/cut")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            serde_json::json!({ "source": source }).to_string(),
        ))
        .unwrap();
    app(state).oneshot(req).await.unwrap().status()
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The next JSON frame the socket sends.
async fn next_frame(ws: &mut Socket) -> serde_json::Value {
    loop {
        let msg = tokio::time::timeout(BOUND, ws.next())
            .await
            .expect("a frame in time")
            .expect("the socket is open")
            .expect("a message");
        if let WsMessage::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

#[tokio::test]
async fn the_socket_sends_the_state_at_once_and_a_cut_right_after_it() {
    let state = test_state().await;
    let slow = add_playlist(&state.pool, "slow").await;
    let app = crate::api::router(state.clone(), None);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/api/v1/control/ws"))
        .await
        .unwrap();

    let first = next_frame(&mut ws).await;
    assert_eq!(first["type"], "program");
    assert_eq!(first["v"], 1);
    assert_eq!(first["source"], serde_json::Value::Null);
    assert!(first["cut_refused"].is_array(), "{first}");

    assert_eq!(cut(state.clone(), slow).await, axum::http::StatusCode::OK);
    // The cut's frame comes with the bus's publication, not a poll: bounded
    // well under a client's own poll, and nothing sends twice the same.
    let deadline = tokio::time::Instant::now() + BOUND;
    let mut seen = Vec::new();
    loop {
        let f = next_frame(&mut ws).await;
        assert!(!seen.contains(&f), "a frame sent twice: {f}");
        seen.push(f.clone());
        if f["source"] == slow {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no frame named the cut"
        );
    }
    ws.close(None).await.unwrap();
}

#[tokio::test]
async fn the_on_air_title_is_read_from_the_video_row() {
    let state = test_state().await;
    let playlist = add_playlist(&state.pool, "titles").await;
    let video: i64 = sqlx::query_scalar(
        "INSERT INTO videos (playlist_id, youtube_id, title) VALUES (?, 'ctrlws00001', 'Way Maker') RETURNING id",
    )
    .bind(playlist)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        super::read_title(&state, Some(video)).await.as_deref(),
        Some("Way Maker")
    );
    assert_eq!(super::read_title(&state, None).await, None);
    assert_eq!(super::read_title(&state, Some(video + 1000)).await, None);
}
