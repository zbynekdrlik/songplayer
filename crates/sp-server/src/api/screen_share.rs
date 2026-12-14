//! #360: `GET /api/v1/share/ws` — the notebook screen share's WebSocket
//! (design #360 comment 7487172530). The page `/zdielat` opens it, sends its
//! hello, then the H.264 access units and the PCM (`sp_core::screen_share`).
//! Every decision is `screen_share::session::Session`'s; this glue only
//! moves messages, stamps their arrival on the program timeline, sends the
//! sharer the share's status every second and closes with the session's
//! code. A socket that sends no hello within [`Limits::hello`] is closed, and
//! so is one that sends nothing for [`Limits::idle`] (the page's heartbeat
//! comes every 2 s): a notebook that fell asleep leaves a half-open socket,
//! which must not hold the only seat. A page of another host is refused
//! before the upgrade (`403`, `sp_core::screen_share::origin_allowed`), and
//! so is a socket over `screen_share::MAX_SOCKETS` (`503`).

use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use sp_core::screen_share::{MAX_FRAME_BYTES, one_line, origin_allowed};
use tokio::time::timeout;
use tracing::warn;

use crate::AppState;
use crate::screen_share::audio_stage::SharePath;
use crate::screen_share::session::{CLOSE_BAD, CLOSE_IDLE, Close, Incoming, Session};

/// How long a socket may stay silent.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Before its hello.
    pub hello: Duration,
    /// Since its last message, once it shares.
    pub idle: Duration,
    /// How often both are checked and the status is sent.
    pub tick: Duration,
}

/// The server's limits.
pub const LIMITS: Limits = Limits {
    hello: Duration::from_secs(10),
    idle: Duration::from_secs(15),
    tick: Duration::from_secs(1),
};

/// A send to a half-open socket is given up after this.
const SEND_WAIT: Duration = Duration::from_secs(5);

/// How long a page has to close its side after the server's close frame.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// Why a socket silent for `silent` is closed now (`None`: it stays).
pub fn overdue(sharing: bool, silent: Duration, limits: &Limits) -> Option<Close> {
    let (limit, code, reason) = if sharing {
        (limits.idle, CLOSE_IDLE, "počítač sa odmlčal")
    } else {
        (limits.hello, CLOSE_BAD, "no hello")
    };
    (silent > limit).then(|| Close {
        code,
        reason: reason.into(),
    })
}

/// #360: a request Cloudflare's edge forwarded through the tunnel carries
/// `cf-ray`; a direct one (the hall's LAN) does not. A direct client that
/// sends one only gets the deeper buffer.
pub fn share_path(headers: &HeaderMap) -> SharePath {
    if headers.contains_key("cf-ray") {
        SharePath::Tunnel
    } else {
        SharePath::Lan
    }
}

/// `GET /api/v1/share/ws`.
#[cfg_attr(test, mutants::skip)]
pub async fn get_share_ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let text = |name| headers.get(name).map(|v| v.to_str().unwrap_or(""));
    let (from, host) = (text(header::ORIGIN), text(header::HOST));
    if !origin_allowed(from, host) {
        let (from, host) = (
            from.map(|t| one_line(t, 120)),
            host.map(|t| one_line(t, 120)),
        );
        warn!(origin = ?from, host = ?host, "screen share: refused — a page of another host");
        return (StatusCode::FORBIDDEN, "a page of another host").into_response();
    }
    let path = share_path(&headers);
    let shared = state.program_bus.share().clone();
    let Some(seat) = shared.open_socket() else {
        warn!("screen share: refused — too many share sockets are open");
        return (StatusCode::SERVICE_UNAVAILABLE, "too many share sockets").into_response();
    };
    ws.max_message_size(MAX_FRAME_BYTES + 64)
        .max_frame_size(MAX_FRAME_BYTES + 64)
        .on_upgrade(move |socket| async move {
            let _seat = seat;
            serve(socket, Session::on(shared, path), LIMITS).await
        })
}

/// The arrival instant on the program timeline, µs (the input thread's
/// boundaries are on the same timeline).
#[cfg_attr(test, mutants::skip)]
fn now_us() -> i64 {
    crate::playback::fleet_shift::timeline_now_100ns() / 10
}

#[cfg_attr(test, mutants::skip)]
async fn serve(mut socket: WebSocket, mut session: Session, limits: Limits) {
    let mut heard = Instant::now();
    let mut tick = tokio::time::interval(limits.tick);
    let close = loop {
        tokio::select! {
            msg = socket.recv() => {
                // Only the page's own messages count: a proxy's ping keeps
                // coming on a connection whose notebook is gone.
                if matches!(msg, Some(Ok(Message::Text(_) | Message::Binary(_)))) {
                    heard = Instant::now();
                }
                let result = match msg {
                    None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break None,
                    Some(Ok(Message::Text(t))) => session.on_message(Incoming::Text(t.as_str()), now_us()),
                    Some(Ok(Message::Binary(b))) => session.on_message(Incoming::Binary(&b), now_us()),
                    Some(Ok(_)) => Ok(()),
                };
                if let Err(close) = result {
                    break Some(close);
                }
            }
            _ = tick.tick() => {
                let sharing = session.generation().is_some();
                if let Some(close) = overdue(sharing, heard.elapsed(), &limits) {
                    warn!(code = close.code, "screen share: a silent socket — closing it");
                    break Some(close);
                }
                if !sharing {
                    continue;
                }
                let status = Message::Text(state_json(&session).into());
                if !matches!(timeout(SEND_WAIT, socket.send(status)).await, Ok(Ok(()))) {
                    break None;
                }
            }
        }
    };
    session.end();
    if let Some(close) = close {
        let frame = CloseFrame {
            code: close.code,
            reason: close.reason.into(),
        };
        let sent = timeout(SEND_WAIT, socket.send(Message::Close(Some(frame)))).await;
        if !matches!(sent, Ok(Ok(()))) {
            warn!("screen share: the close frame could not be sent");
            return;
        }
        // Read on until the page closed too: a socket dropped with messages
        // unread is reset, and a reset can take the close frame with it.
        let rest = async { while let Some(Ok(_)) = socket.recv().await {} };
        let _ = timeout(CLOSE_WAIT, rest).await;
    }
}

fn state_json(session: &Session) -> String {
    serde_json::to_string(&session.shared().status()).unwrap_or_default()
}

#[cfg(test)]
#[path = "screen_share_tests.rs"]
mod tests;
