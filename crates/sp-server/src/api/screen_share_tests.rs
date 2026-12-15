//! #360: `GET /api/v1/share/ws` over a real socket (the router on a local
//! listener, a tokio-tungstenite client): the hello starts the session, the
//! frames reach the buffers, the sharer gets the status every second, a
//! second sharer and a wrong first message are closed with their codes, and
//! a closed socket ends the session.

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use sp_core::screen_share::{KIND_AUDIO, KIND_VIDEO_KEY, ShareStatus, encode_frame};
use tokio_tungstenite::tungstenite::Message;

use crate::AppState;
use crate::api::routes::tests::test_state;

const HELLO: &str = r#"{"type":"hello","name":"Chrome Windows","video":{"codec":"avc1.42E028","width":1280,"height":720},"audio":{"rate":48000,"channels":2}}"#;
const BOUND: Duration = Duration::from_secs(10);

async fn serve() -> (AppState, String) {
    let state = test_state().await;
    let app = crate::api::router(state.clone(), None);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (state, format!("ws://{addr}/api/v1/share/ws"))
}

async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + BOUND;
    while !ready() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The close code the server ends with (reading past any status text).
async fn close_code(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Option<u16> {
    loop {
        match tokio::time::timeout(BOUND, ws.next()).await.ok()? {
            Some(Ok(Message::Close(Some(frame)))) => return Some(u16::from(frame.code)),
            Some(Ok(Message::Close(None))) | None | Some(Err(_)) => return None,
            Some(Ok(_)) => {}
        }
    }
}

#[tokio::test]
async fn a_sharer_sends_its_hello_and_frames_and_gets_its_status() {
    let (state, url) = serve().await;
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    ws.send(Message::Text(HELLO.into())).await.unwrap();
    ws.send(Message::Binary(
        encode_frame(KIND_VIDEO_KEY, 0, b"\x00\x00\x00\x01e").into(),
    ))
    .await
    .unwrap();
    ws.send(Message::Binary(
        encode_frame(KIND_AUDIO, 0, &[0; 4 * 480]).into(),
    ))
    .await
    .unwrap();
    let share = state.program_bus.share().clone();
    wait_until("the frames arrive", || {
        share.video().queued() == 1 && share.playout().frames() == 480
    })
    .await;
    // The status comes every second.
    let status: ShareStatus = loop {
        match tokio::time::timeout(BOUND, ws.next()).await.unwrap() {
            Some(Ok(Message::Text(t))) => break serde_json::from_str(t.as_str()).unwrap(),
            Some(Ok(_)) => {}
            other => panic!("no status: {other:?}"),
        }
    };
    assert!(status.connected);
    assert_eq!(status.sharer.as_deref(), Some("Chrome Windows"));
    ws.close(None).await.unwrap();
    wait_until("the session ends", || share.session().is_none()).await;
}

#[tokio::test]
async fn a_second_sharer_is_closed_busy_and_a_bad_first_message_bad() {
    let (state, url) = serve().await;
    let (mut first, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    first.send(Message::Text(HELLO.into())).await.unwrap();
    let share = state.program_bus.share().clone();
    wait_until("the first session", || share.session().is_some()).await;
    let (mut second, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    second.send(Message::Text(HELLO.into())).await.unwrap();
    assert_eq!(close_code(&mut second).await, Some(4409));
    let (mut wrong, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    wrong
        .send(Message::Binary(vec![1, 2, 3].into()))
        .await
        .unwrap();
    assert_eq!(close_code(&mut wrong).await, Some(4400));
    assert!(share.session().is_some(), "the first sharer stays");
}

async fn open_from(url: &str, origin: &str) -> Result<(), u16> {
    use tokio_tungstenite::tungstenite::Error;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert("Origin", origin.parse().unwrap());
    match tokio_tungstenite::connect_async(req).await {
        Ok(_) => Ok(()),
        Err(Error::Http(resp)) => Err(resp.status().as_u16()),
        Err(e) => panic!("{e}"),
    }
}

#[tokio::test]
async fn a_page_of_another_host_is_refused_before_the_upgrade() {
    let (_state, url) = serve().await;
    let own = url
        .replace("ws://", "http://")
        .replace("/api/v1/share/ws", "");
    assert_eq!(open_from(&url, "https://evil.example").await, Err(403));
    assert_eq!(open_from(&url, "null").await, Err(403));
    assert_eq!(open_from(&url, &own).await, Ok(()));
}

#[test]
fn a_silent_socket_is_overdue_after_its_own_limit() {
    use super::{LIMITS, overdue};
    let s = Duration::from_secs;
    assert_eq!(overdue(false, s(10), &LIMITS), None);
    assert_eq!(overdue(false, s(11), &LIMITS).unwrap().code, 4400);
    assert_eq!(overdue(true, s(15), &LIMITS), None);
    assert_eq!(overdue(true, s(16), &LIMITS).unwrap().code, 4408);
}

/// A half-open socket (a notebook asleep): nothing comes and nothing closes
/// it. Only the page's own messages keep the seat, a ping does not.
#[tokio::test]
async fn a_sharer_that_falls_silent_gives_the_seat_free_a_heartbeat_keeps_it() {
    use axum::extract::ws::WebSocketUpgrade;
    let shared = std::sync::Arc::new(crate::screen_share::ShareShared::default());
    let limits = super::Limits {
        hello: BOUND,
        idle: Duration::from_secs(1),
        tick: Duration::from_millis(20),
    };
    let seat = shared.clone();
    let app = axum::Router::new().route(
        "/",
        axum::routing::get(move |ws: WebSocketUpgrade| {
            let session = crate::screen_share::session::Session::new(seat.clone());
            async move { ws.on_upgrade(move |s| super::serve(s, session, limits)) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    ws.send(Message::Text(HELLO.into())).await.unwrap();
    wait_until("the session", || shared.session().is_some()).await;
    // Beats for over twice the limit: the seat is kept.
    for _ in 0..25 {
        ws.send(Message::Text(r#"{"type":"beat"}"#.into()))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(shared.session().is_some());
    // Pings only (a proxy on a dead connection): the seat is given free.
    let deadline = tokio::time::Instant::now() + BOUND;
    while shared.session().is_some() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the seat stays taken"
        );
        let _ = ws.send(Message::Ping(Vec::new().into())).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(close_code(&mut ws).await, Some(4408));
}

#[tokio::test]
async fn one_socket_too_many_is_refused() {
    let (state, url) = serve().await;
    let share = state.program_bus.share().clone();
    let mut seats: Vec<_> = std::iter::from_fn(|| share.open_socket()).collect();
    assert_eq!(seats.len(), crate::screen_share::MAX_SOCKETS);
    let own = url
        .replace("ws://", "http://")
        .replace("/api/v1/share/ws", "");
    assert_eq!(open_from(&url, &own).await, Err(503));
    seats.pop();
    assert_eq!(open_from(&url, &own).await, Ok(()));
}

/// The server's close frame must reach a page that still streams. A socket
/// dropped with messages unread is reset, and the reset can take the frame
/// with it (Windows, run 48483018862): the sharer then never reads why.
#[tokio::test]
async fn a_refused_page_that_still_streams_gets_its_close_frame() {
    let (state, url) = serve().await;
    let (mut first, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    first.send(Message::Text(HELLO.into())).await.unwrap();
    let share = state.program_bus.share().clone();
    wait_until("the first sharer", || share.session().is_some()).await;
    let (mut second, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    second.send(Message::Text(HELLO.into())).await.unwrap();
    wait_until("the refusal", || share.status().refused == 1).await;
    let pcm = encode_frame(KIND_AUDIO, 0, &[0; 1920]);
    for k in 0..50 {
        let sent = second.send(Message::Binary(pcm.clone().into())).await;
        assert!(sent.is_ok(), "message {k}: the connection was reset");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(close_code(&mut second).await, Some(4409));
    assert_eq!(share.status().sound_frames, 0, "a refused page's sound");
}

/// #360: a socket Cloudflare's edge forwarded (it carries `cf-ray`) is a
/// tunnel share; any other is the LAN's.
#[test]
fn a_request_with_cf_ray_came_through_the_tunnel() {
    use crate::screen_share::audio_stage::SharePath;
    let mut headers = axum::http::HeaderMap::new();
    assert_eq!(super::share_path(&headers), SharePath::Lan);
    headers.insert("host", "10.77.9.201:8920".parse().unwrap());
    assert_eq!(super::share_path(&headers), SharePath::Lan);
    headers.insert("cf-ray", "8f1d2c3b4a5e6f70-VIE".parse().unwrap());
    assert_eq!(super::share_path(&headers), SharePath::Tunnel);
}

/// #360 review: the socket's `cf-ray` reaches the session — a share through
/// the tunnel is claimed on `SharePath::Tunnel`, one without it on the LAN.
#[tokio::test]
async fn a_socket_with_cf_ray_is_claimed_as_a_tunnel_share() {
    use crate::screen_share::audio_stage::SharePath;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    for (cf_ray, want) in [(true, SharePath::Tunnel), (false, SharePath::Lan)] {
        let (state, url) = serve().await;
        let mut request = url.as_str().into_client_request().unwrap();
        if cf_ray {
            request
                .headers_mut()
                .insert("cf-ray", "8f1d2c3b4a5e6f70-VIE".parse().unwrap());
        }
        let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        ws.send(Message::Text(HELLO.into())).await.unwrap();
        let share = state.program_bus.share().clone();
        let path = tokio::time::timeout(BOUND, async {
            loop {
                if let Some(s) = share.session() {
                    return s.path;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the hello claims the session");
        assert_eq!(path, want, "cf-ray {cf_ray}");
        ws.close(None).await.ok();
    }
}
