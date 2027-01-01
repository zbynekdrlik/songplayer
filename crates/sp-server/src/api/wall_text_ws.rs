//! #451: `GET /api/v1/wall/text/ws`, the words that belong on the wall now
//! (`resolume::wall_text`), pushed to who draws them (wall-bridge). The
//! contract is `docs/control-api.md`, "The words on the wall".
//!
//! One-way, as the controller socket: the whole state on connect, then at
//! every change, at the moment Arena gets it. What a client sends is read
//! only to see the socket close. At most [`MAX_CLIENTS`] sockets at once.

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures::{SinkExt, StreamExt};
use serde::Serialize;
use tokio::sync::watch;
use tracing::{info, warn};

use super::control_ws::{MAX_CLIENTS, Seat, Seats};
use crate::AppState;
use crate::resolume::wall_text::WallText;

/// The contract's version, in every frame.
pub const WALL_TEXT_VERSION: u32 = 1;

/// One frame: all the words.
#[derive(Serialize)]
struct Frame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    v: u32,
    #[serde(flatten)]
    text: &'a WallText,
}

static SEATS: Seats = Seats::new(MAX_CLIENTS);

/// `GET /api/v1/wall/text/ws`.
pub async fn wall_text_ws(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    let Some(seat) = SEATS.take() else {
        warn!(
            max = MAX_CLIENTS,
            "wall text socket refused: every seat is taken"
        );
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "at most 16 wall text sockets at once",
        )
            .into_response();
    };
    let text = state.resolume_registry.wall_text();
    ws.on_upgrade(move |socket| serve(socket, text, seat))
        .into_response()
}

/// One reader's loop, until its socket closes.
async fn serve(socket: WebSocket, mut text: watch::Receiver<WallText>, _seat: Seat<'static>) {
    let (mut write, mut read) = socket.split();
    info!(open = SEATS.taken(), "wall text socket: a reader connected");
    loop {
        let frame = serde_json::to_string(&Frame {
            kind: "wall_text",
            v: WALL_TEXT_VERSION,
            text: &text.borrow_and_update(),
        });
        let Ok(frame) = frame else { break };
        if write.send(Message::Text(frame.into())).await.is_err() {
            break;
        }
        let gone = loop {
            tokio::select! {
                changed = text.changed() => break changed.is_err(),
                msg = read.next() => {
                    if matches!(msg, None | Some(Err(_)) | Some(Ok(Message::Close(_)))) {
                        break true;
                    }
                }
            }
        };
        if gone {
            break;
        }
    }
    info!("wall text socket: a reader left");
}

#[cfg(test)]
#[path = "wall_text_ws_tests.rs"]
mod tests;
