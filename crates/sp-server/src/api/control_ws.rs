//! #410: `GET /api/v1/control/ws`, the program's state pushed to a
//! controller (the Companion module), so a cut lights its button at once
//! instead of at the next poll. The contract is `docs/control-api.md`.
//!
//! One-way: the server sends JSON text frames, each the WHOLE state (never
//! a diff), once on connect and again whenever it differs from the frame
//! sent last ([`Gate`]). The loop wakes on the bus's on-air watch, which is
//! published on EVERY cut, and on a [`TICK`] for the rest: a fade's end, an
//! item change. `cut_refused` is read from the database at most every
//! [`REFUSED_EVERY`], and the on-air title only when the item's video
//! changes ([`TitleCache`]), so a tick costs no database read.
//!
//! What a client sends is read only to see the socket close. At most
//! [`MAX_CLIENTS`] sockets at once ([`Seats`]); one more is refused with a
//! 503 before the upgrade. The Dante guard drops a connection on a Dante
//! address before this handler runs, as on all of 8920.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures::{SinkExt, StreamExt};
use serde::Serialize;
use tracing::{info, warn};

use crate::AppState;
use crate::playback::program_bus::ProgramStatus;
use crate::playback::program_switch::{RefusedSource, refused_sources};

/// The contract's version, in every frame.
pub const CONTROL_VERSION: u32 = 1;
/// At most this many controller sockets at once (the cap the deleted #213
/// facade had).
pub const MAX_CLIENTS: usize = 16;
/// How often the loop looks at the state besides a cut.
pub const TICK: Duration = Duration::from_millis(100);
/// How often `cut_refused` is read from the database.
pub const REFUSED_EVERY: Duration = Duration::from_secs(2);

/// One frame: the program's whole state for a controller.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ControlFrame {
    /// Always `"program"`.
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// [`CONTROL_VERSION`].
    pub v: u32,
    /// The source on program: a playlist id, `-2` Blank, `-3`
    /// Zdieľanie NB; `null` before any.
    pub source: Option<i64>,
    /// #450: the source its sound comes from.
    pub sound_source: Option<i64>,
    /// #450: the sound was chosen apart from the picture.
    pub sound_held: bool,
    /// A transition window is running.
    pub fading: bool,
    /// The playlists a cut refuses now; `null` while they cannot be read.
    pub cut_refused: Option<Vec<ControlRefused>>,
    /// The item SP-program shows; `null` while none.
    pub on_air: Option<ControlOnAir>,
}

/// A playlist a cut refuses now, with its reason code
/// (`sp_core::program_refusal`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ControlRefused {
    pub source: i64,
    pub reason: &'static str,
}

/// The item on air.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ControlOnAir {
    pub playlist_id: i64,
    pub video_id: i64,
    /// `null` when the video's row cannot be read.
    pub title: Option<String>,
}

/// The item on air as the bus names it: (playlist, video).
pub type ItemOnAir = (i64, i64);

/// The frame for these facts (`program`: the sources and the transition).
pub fn frame(
    program: &ProgramStatus,
    refused: Option<&[RefusedSource]>,
    item: Option<ItemOnAir>,
    title: Option<&str>,
) -> ControlFrame {
    ControlFrame {
        kind: "program",
        v: CONTROL_VERSION,
        source: program.source,
        sound_source: program.sound_source,
        sound_held: program.sound_held,
        fading: program.transition.active.is_some(),
        cut_refused: refused.map(|list| {
            list.iter()
                .map(|r| ControlRefused {
                    source: r.source,
                    reason: r.reason,
                })
                .collect()
        }),
        on_air: item.map(|(playlist_id, video_id)| ControlOnAir {
            playlist_id,
            video_id,
            title: title.map(str::to_string),
        }),
    }
}

/// Lets a frame through only when it differs from the one sent last.
#[derive(Debug, Default)]
pub struct Gate {
    last: Option<ControlFrame>,
}

impl Gate {
    /// The frame to send, or `None` when it is the one sent last.
    pub fn next(&mut self, frame: ControlFrame) -> Option<ControlFrame> {
        if self.last.as_ref() == Some(&frame) {
            return None;
        }
        self.last = Some(frame.clone());
        Some(frame)
    }
}

/// The on-air video's title, read once per video.
#[derive(Debug, Default)]
pub struct TitleCache {
    video_id: Option<i64>,
    title: Option<String>,
}

impl TitleCache {
    /// Whether `video_id` is not the video whose title is held.
    pub fn needs_read(&self, video_id: Option<i64>) -> bool {
        self.video_id != video_id
    }

    /// Hold `title` as `video_id`'s.
    pub fn store(&mut self, video_id: Option<i64>, title: Option<String>) {
        self.video_id = video_id;
        self.title = title;
    }

    /// The title held.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }
}

/// Whether `cut_refused` is due a read: never read, or read at least
/// [`REFUSED_EVERY`] ago.
pub fn refused_due(read_at: Option<Instant>, now: Instant) -> bool {
    read_at.is_none_or(|at| now.saturating_duration_since(at) >= REFUSED_EVERY)
}

/// The controller sockets open now, at most `max`.
#[derive(Debug)]
pub struct Seats {
    taken: AtomicUsize,
    max: usize,
}

impl Seats {
    pub const fn new(max: usize) -> Self {
        Self {
            taken: AtomicUsize::new(0),
            max,
        }
    }

    /// A seat, or `None` when all `max` are taken.
    pub fn take(&self) -> Option<Seat<'_>> {
        // An explicit loop: `fetch_update` is deprecated (renamed
        // `try_update`, newer than the workspace MSRV).
        let mut n = self.taken.load(Ordering::Acquire);
        loop {
            if n >= self.max {
                return None;
            }
            match self
                .taken
                .compare_exchange_weak(n, n + 1, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return Some(Seat(self)),
                Err(now) => n = now,
            }
        }
    }

    /// How many seats are taken.
    pub fn taken(&self) -> usize {
        self.taken.load(Ordering::Acquire)
    }
}

/// A taken seat; dropping it frees the seat.
#[derive(Debug)]
pub struct Seat<'a>(&'a Seats);

impl Drop for Seat<'_> {
    fn drop(&mut self) {
        self.0.taken.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The process's controller seats.
static SEATS: Seats = Seats::new(MAX_CLIENTS);

/// `GET /api/v1/control/ws`.
pub async fn control_ws(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    let Some(seat) = SEATS.take() else {
        warn!(
            max = MAX_CLIENTS,
            "control socket refused: every seat is taken"
        );
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "at most 16 controller sockets at once",
        )
            .into_response();
    };
    ws.on_upgrade(move |socket| serve(socket, state, seat))
        .into_response()
}

/// The on-air video's title (`None` when its row cannot be read: WARNed).
async fn read_title(state: &AppState, video_id: Option<i64>) -> Option<String> {
    let video_id = video_id?;
    sqlx::query_scalar::<_, Option<String>>("SELECT title FROM videos WHERE id = ?")
        .bind(video_id)
        .fetch_optional(&state.pool)
        .await
        .inspect_err(|e| warn!(%e, video_id, "control socket: reading the on-air title failed"))
        .ok()
        .flatten()
        .flatten()
}

/// One controller's loop, until its socket closes.
async fn serve(socket: WebSocket, state: AppState, _seat: Seat<'static>) {
    let (mut write, mut read) = socket.split();
    let mut on_air = state.program_bus.on_air();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut gate = Gate::default();
    let mut titles = TitleCache::default();
    let mut refused: Option<Vec<RefusedSource>> = None;
    let mut refused_at: Option<Instant> = None;
    info!(
        open = SEATS.taken(),
        "control socket: a controller connected"
    );
    loop {
        let now = Instant::now();
        if refused_due(refused_at, now) {
            refused = refused_sources(&state.pool)
                .await
                .inspect_err(|e| warn!(%e, "control socket: reading the refused cuts failed"))
                .ok();
            refused_at = Some(now);
        }
        let status = state.program_bus.status();
        let item = state
            .program_bus
            .item()
            .on_air()
            .map(|i| (i.playlist_id, i.video_id));
        let video_id = item.map(|(_, video_id)| video_id);
        if titles.needs_read(video_id) {
            let title = read_title(&state, video_id).await;
            titles.store(video_id, title);
        }
        let next = frame(&status, refused.as_deref(), item, titles.title());
        if let Some(sent) = gate.next(next) {
            let Ok(text) = serde_json::to_string(&sent) else {
                break;
            };
            if write.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
        tokio::select! {
            changed = on_air.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            _ = tick.tick() => {}
            msg = read.next() => {
                if matches!(msg, None | Some(Err(_)) | Some(Ok(Message::Close(_)))) {
                    break;
                }
            }
        }
    }
    info!("control socket: a controller left");
}

#[cfg(test)]
#[path = "control_ws_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "control_api_doc_tests.rs"]
mod doc_tests;
