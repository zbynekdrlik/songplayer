//! The program output API (#209, B1 of EPIC #174).
//!
//! - `GET /api/v1/program` — the selected program source, the source before
//!   the latest cut, the cut boundary, and the `SP-program` health counters.
//! - `POST /api/v1/program/cut {"source": <playlist_id>}` — cut the program to
//!   that playlist's output on the boundary after next (frame-accurate, see
//!   `playback::program_bus`). `404` for an unknown playlist. The selection is
//!   persisted first (setting `program_source`) and restored at startup.
//!   `{"source": -2}` (`PROGRAM_BLANK_ID`, #245) cuts to Blank, SongPlayer's
//!   own black: always accepted. `{"source": -3}` (`PROGRAM_SHARE_ID`, #360) cuts to
//!   the notebook screen share "Zdieľanie NB" — only while a sharer is
//!   connected (`share.connected`), else `404`.
//!   #450: `{"sound": <playlist_id>}` puts that playlist's SOUND alone on
//!   program and holds it, `{"sound": null}` gives the sound back to the
//!   picture; both answers name `sound_source` and `sound_held`.
//!   #221 L4a: the cut goes through the ONE switch path
//!   (`program_switch::switch_program`), under the bus's `switch_order`.
//!   #221 B4 step 6: cg OBS is told nothing (the legacy mirror is deleted).
//!   #221 ROZHODNUTÉ 6022247729: a playlist that is inactive or whose
//!   catalog names no scene is refused with `409` + `{reason, error}` (every
//!   consumer takes SP-program, so the cut would black them all). #410:
//!   this is the cut every controller takes (Companion's module,
//!   `docs/control-api.md`); the #213 obs-websocket facade is deleted.
//!
//! Both answer the program state plus `outputs` (#233): every audio output
//! of the list in list order (`playback::audio_out::OutputStatus`: id, type,
//! name, enabled, state + reason, rate, format, channels, delay, latency,
//! blocks sent / dropped, and a VBAN entry's #210 telemetry under `vban` —
//! the top-level `vban` block is gone), `audio_network_rate` and
//! `outputs_problems` (stored entries this version could not run);
//! `share`, the screen share's (#360), and `degraded_reason` (#221
//! B4 step 6: "no NDI receiver on SP-program" while a source is on program
//! and nothing receives `SP-program`, `ndi_health_expect`; #279: NDI's
//! picture no longer comes back from the graphics card). The program
//! state itself carries `transition` (#215): the transition the next cut
//! uses, the running window and the transition counters. #223 S2: `max`, the
//! `SP-program-MAX` output (`playback::program_max::MaxStatus`: the setting,
//! the `program-max` thread's state, the counters and the GPU / Spout cost
//! p99s). #221 L5 deleted the `follow` block (the OBS follow) and B4 step 6
//! the `legacy_cg` record. `cut_refused` (ROZHODNUTÉ 6022247729) lists the
//! playlists a cut refuses now, `{source, reason}` in id order
//! (`program_switch::refused_sources`, the cut's own rule; `null` when the
//! playlists cannot be read): the dashboard disables their buttons.
//!
//! #228: both answers also carry `burn_on` (the 911014 burn switch, default
//! off, never persisted), `burned_boundaries` (since the start) and
//! `on_air_item`: the item the `SP-program` sender put on the wire last
//! (`playback::program_item::ItemStatus`: playlist, video, `started_at_utc_ns`,
//! `position_ms`, `frame`, `frame_utc_ns`) with the video's `youtube_id` and
//! `title` from the store, `null` while no item frame of the source on
//! program went out. `POST /api/v1/program/burn {"on": bool}` turns the burn
//! on or off: `200 {"burn_on": bool}`.
//!
//! #243 follow-up: `POST /api/v1/program/spout/quiesce` — a deploy asks it
//! right before it kills SongPlayer (`scripts/spout-quiesce.ps1`); the
//! `program-max` thread drops both Spout senders and makes no Spout call
//! while the quiesce holds (60 s from the last ask), and `max.state` reads
//! `quiesced` (`202 {"state"}`).
//!
//! #407: `POST /api/v1/program/ndi-alpha {"on": bool}` sends NDI
//! `SP-program` with its alpha (UYVA, #388) or as UYVY, in memory only (a
//! restart sends UYVA): `200 {"ndi_alpha": bool}`. A measurement of what the
//! alpha costs on the wire, never a setting. Both answers carry `ndi_alpha`,
//! and `ndi.fourcc` names the FourCC on the wire.
//!
//! #279: both answers also carry `ndi` (`playback::ndi_feed::NdiStatus`):
//! NDI's picture is the compositor's readback, one slot late: `delay_slots`,
//! `fourcc`, `stale` (no picture comes back), the delay line's counters and
//! the readback's p99s.

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use sp_core::config::{PROGRAM_BLANK_ID, PROGRAM_SHARE_ID};
use sp_core::screen_share::ShareStatus;

use crate::AppState;
use crate::playback::audio_out::OutputStatus;
use crate::playback::ndi_feed::{self, NdiStatus, READBACK_STALE_REASON};
use crate::playback::ndi_health_expect::program_degraded_reason;
use crate::playback::program_bus::{ProgramBus, ProgramStatus};
use crate::playback::program_item::ItemStatus;
use crate::playback::program_max::{GpuStatus, MaxStatus};
use crate::playback::program_switch::{
    Ask, AskSound, RefusedSource, SourceError, refused_sources, switch_program,
};
use crate::playback::program_trace::TraceAnswer;
use crate::playback::wallclock::utc_now_100ns;

/// Body of `POST /api/v1/program/cut`.
#[derive(Debug, Deserialize)]
pub struct CutRequest {
    /// The playlist whose output goes on program, `-2` Blank or `-3` the
    /// screen share; left out, the picture stays.
    #[serde(default)]
    pub source: Option<i64>,
    /// #450: the playlist whose sound alone goes on program and is held;
    /// `null` = the sound follows the picture; left out, the rule
    /// (`program_switch::held_after`).
    #[serde(default, deserialize_with = "named")]
    pub sound: Option<Option<i64>>,
}

/// A field that is there, `null` too, as `Some`.
fn named<'de, D>(field: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::deserialize(field).map(Some)
}

/// The `409` body of a refused cut (#221 ROZHODNUTÉ 6022247729): the reason
/// code (`sp_core::program_refusal`, which the dashboard turns into its
/// Slovak text) and the reason in words.
#[derive(Debug, Serialize)]
pub struct CutRefusedBody {
    pub reason: &'static str,
    pub error: &'static str,
}

/// The body of both program routes: the program state + the audio outputs'
/// and the screen share's telemetry, and SP-program's receiver expectation.
#[derive(Debug, Serialize)]
pub struct ProgramResponse {
    #[serde(flatten)]
    pub program: ProgramStatus,
    /// #221 B4 step 6: SP-program's degraded reason — a source is on
    /// program and nothing receives `SP-program` (`null` otherwise, and
    /// before the sender polled its receivers); #279: else that NDI's
    /// picture does not come back from the graphics card (`ndi.stale`);
    /// #305 item 3: else `ndi.discoverable`'s: "SP-program not discoverable
    /// on the network", or (#357) "SP-program listed on the Dante network".
    pub degraded_reason: Option<&'static str>,
    /// #233: every audio output, in list order.
    pub outputs: Vec<OutputStatus>,
    /// #233: the network sample rate an output at "network" runs at.
    pub audio_network_rate: u32,
    /// #233: stored entries this version could not run (named, skipped).
    pub outputs_problems: Vec<String>,
    /// #360: the notebook screen share (source `-3`).
    pub share: ShareStatus,
    pub max: MaxStatus,
    /// #279 P1b: NDI `SP-program`'s delay line; #403: its
    /// audio's gain.
    pub ndi: NdiAnswer,
    /// #279 P3a: how the compositor drew the pictures (ring slots in place
    /// vs CPU pictures) and the ring slots' failures.
    pub gpu: GpuStatus,
    /// #221 ROZHODNUTÉ 6022247729: the playlists a cut refuses now (`null`
    /// when the playlists cannot be read).
    pub cut_refused: Option<Vec<RefusedSource>>,
    /// #228: the 911014 burn switch, and the boundaries burned since start.
    pub burn_on: bool,
    /// #407: NDI `SP-program` sends its alpha (UYVA); `false` = UYVY.
    pub ndi_alpha: bool,
    pub burned_boundaries: u64,
    /// #228: the item on the wire (`null`: none).
    pub on_air_item: Option<OnAirItem>,
}

/// #228: the item on `SP-program`, as the sender last put it on the wire,
/// with its video's YouTube id and title from the store (`null` when the
/// row cannot be read).
#[derive(Debug, Serialize)]
pub struct OnAirItem {
    #[serde(flatten)]
    pub item: ItemStatus,
    pub youtube_id: Option<String>,
    pub title: Option<String>,
}

/// #403: `ndi` = NDI `SP-program`'s own status + its audio's gain (dB,
/// `program_ndi_gain_db` as the outputs task last applied it).
#[derive(Debug, Serialize)]
pub struct NdiAnswer {
    #[serde(flatten)]
    pub status: NdiStatus,
    pub gain_db: f64,
    /// Frames NDI's own gain limiter scaled (#403 review: its work above
    /// 0 dB is visible).
    pub gain_limited_frames: u64,
}

/// The body of `POST /api/v1/program/burn`.
#[derive(Debug, Deserialize)]
pub struct BurnRequest {
    pub on: bool,
}

/// The answer of `POST /api/v1/program/burn`: the switch as it is now.
#[derive(Debug, Serialize)]
pub struct BurnAnswer {
    pub burn_on: bool,
}

/// The body of `POST /api/v1/program/ndi-alpha` (#407).
#[derive(Debug, Deserialize)]
pub struct NdiAlphaRequest {
    pub on: bool,
}

/// The answer of `POST /api/v1/program/ndi-alpha`: the switch as it is now.
#[derive(Debug, Serialize)]
pub struct NdiAlphaAnswer {
    pub ndi_alpha: bool,
}

/// The answer of `POST /api/v1/program/spout/quiesce` (#243 follow-up):
/// `max.state` as it is when the answer is made. The thread quiesces on its
/// own time (its boundary in flight first): poll `GET /api/v1/program`
/// until `max.state` reads `quiesced`.
#[derive(Debug, Serialize)]
pub struct QuiesceAnswer {
    pub state: String,
}

impl ProgramResponse {
    fn new(
        bus: &ProgramBus,
        program: ProgramStatus,
        cut_refused: Option<Vec<RefusedSource>>,
        on_air_item: Option<OnAirItem>,
    ) -> Self {
        let degraded_reason = degraded_reason(bus, &program);
        let mut ndi = bus.max().ndi_status();
        let ndi_alpha = bus.item().ndi_alpha();
        ndi.fourcc = ndi_feed::wire_fourcc(ndi_alpha); // #407: what goes out
        Self {
            program,
            degraded_reason,
            outputs: bus.outputs().status(),
            audio_network_rate: bus.outputs().network_rate(),
            outputs_problems: bus.outputs().problems(),
            share: bus.share().status(),
            max: bus.max().status(),
            ndi: NdiAnswer {
                status: ndi,
                gain_db: bus.outputs().ndi_gain_db(),
                gain_limited_frames: bus.outputs().ndi_gain_limited_frames(),
            },
            gpu: bus.max().gpu_status(),
            cut_refused,
            burn_on: bus.item().burn_on(),
            ndi_alpha,
            burned_boundaries: bus.item().burned(),
            on_air_item,
        }
    }
}

/// `degraded_reason` (also the rig-service status's, #405): the receiver
/// reason first, else #279 the stale readback's (the receivers see a
/// standing picture), else #305 item 3 the discoverability's (not
/// discoverable, or #357 listed on the Dante network).
pub(crate) fn degraded_reason(bus: &ProgramBus, program: &ProgramStatus) -> Option<&'static str> {
    let health = &program.health;
    let polled = health.receivers_polled.then_some(health.connections);
    program_degraded_reason(program.source, polled)
        .or_else(|| bus.max().ndi.stale().then_some(READBACK_STALE_REASON))
        .or_else(|| bus.max().ndi_status().discoverable.degraded_reason())
}

/// #228: the item on the wire, with its video's YouTube id and title (both
/// `null` when the row cannot be read: WARNed).
async fn on_air_item(state: &AppState) -> Option<OnAirItem> {
    let item = state.program_bus.item().on_air()?;
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT youtube_id, title FROM videos WHERE id = ?",
    )
    .bind(item.video_id)
    .fetch_optional(&state.pool)
    .await
    .inspect_err(
        |e| warn!(%e, video_id = item.video_id, "program: reading the on-air item's video failed"),
    )
    .ok()
    .flatten();
    let (youtube_id, title) = row.map_or((None, None), |(id, title)| (Some(id), title));
    Some(OnAirItem {
        item,
        youtube_id,
        title,
    })
}

/// The playlists a cut refuses now; `None` (WARN) when they cannot be read.
async fn cut_refused(state: &AppState) -> Option<Vec<RefusedSource>> {
    refused_sources(&state.pool)
        .await
        .inspect_err(|e| warn!(%e, "program: reading the playlists a cut refuses failed"))
        .ok()
}

/// `GET /api/v1/program`.
pub async fn get_program(State(state): State<AppState>) -> Json<ProgramResponse> {
    let refused = cut_refused(&state).await;
    let item = on_air_item(&state).await;
    let bus = &state.program_bus;
    Json(ProgramResponse::new(bus, bus.status(), refused, item))
}

/// `POST /api/v1/program/burn {"on": bool}` (#228): turn the 911014 burn on
/// `SP-program` on or off — in memory only, a restart starts it off. `200`
/// with the switch as it is now.
pub async fn post_program_burn(
    State(state): State<AppState>,
    Json(body): Json<BurnRequest>,
) -> Json<BurnAnswer> {
    let item = state.program_bus.item();
    item.set_burn(body.on);
    info!(
        on = body.on,
        "program: the 911014 burn on SP-program switched"
    );
    Json(BurnAnswer {
        burn_on: item.burn_on(),
    })
}

/// `POST /api/v1/program/ndi-alpha {"on": bool}` (#407): NDI `SP-program`
/// with its alpha (UYVA) or as UYVY — in memory only, a restart sends UYVA.
/// `200` with the switch as it is now.
pub async fn post_program_ndi_alpha(
    State(state): State<AppState>,
    Json(body): Json<NdiAlphaRequest>,
) -> Json<NdiAlphaAnswer> {
    let item = state.program_bus.item();
    item.set_ndi_alpha(body.on);
    info!(
        on = body.on,
        fourcc = ndi_feed::wire_fourcc(body.on),
        "program: NDI SP-program's alpha switched (#407 measurement)"
    );
    Json(NdiAlphaAnswer {
        ndi_alpha: item.ndi_alpha(),
    })
}

/// `POST /api/v1/program/spout/quiesce` (#243 follow-up): a deploy step asks
/// it right before it kills SongPlayer (`scripts/spout-quiesce.ps1`). The
/// `program-max` thread, the only thread that calls Spout, drops both Spout
/// senders (`SP-program-MAX`, `SP-program`) and makes no Spout call while
/// the quiesce holds, so none runs when the kill lands. A kill mid-call can
/// leave one of Spout's locks abandoned: Spout 2.007.017 never gives such a
/// lock back, and the receiver it is handed to (Arena) keeps Spout's sender
/// list for good (PP, 12.10.2026). The quiesce holds
/// `program_max::QUIESCE_EXPIRY` (60 s) from the last ask (a repeated ask
/// renews it); a process the deploy did not stop (a cancelled run, a
/// failed kill) then serves again, with one WARN. `202` with `max.state`
/// now.
///
/// Not limited to loopback callers: no route of this API checks its caller
/// (a LAN page can already switch MAX off through the settings PATCH, or
/// cut the program to Blank), and a loopback check would not make it
/// local-only either: the box's cloudflared tunnel connects from 127.0.0.1.
pub async fn post_spout_quiesce(
    State(state): State<AppState>,
) -> (StatusCode, Json<QuiesceAnswer>) {
    let max = state.program_bus.max();
    if max.quiesce() {
        info!("program max: quiesce asked (the process is about to be stopped)");
    }
    let answer = QuiesceAnswer {
        state: max.status().state,
    };
    (StatusCode::ACCEPTED, Json(answer))
}

/// The refusal of a playlist that does not exist, `None` when it does.
async fn unknown_playlist(state: &AppState, pid: i64) -> Option<Response> {
    let exists = sqlx::query("SELECT id FROM playlists WHERE id = ?")
        .bind(pid)
        .fetch_optional(&state.pool)
        .await;
    match exists {
        Ok(Some(_)) => None,
        Ok(None) => Some((StatusCode::NOT_FOUND, "unknown playlist").into_response()),
        Err(e) => Some((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()),
    }
}

/// `POST /api/v1/program/cut` — `200` + the new program state, `400` for a
/// body that names neither a source nor a sound, `404` for an unknown
/// source or a screen share nobody is connected to, `409` for a playlist
/// that is inactive or whose catalog names no scene (#221 ROZHODNUTÉ
/// 6022247729), `500` when the playlists cannot be read or the selection
/// cannot be persisted (then nothing is cut). #221 L4a: through the one
/// switch path (`switch_program`).
pub async fn post_program_cut(
    State(state): State<AppState>,
    Json(body): Json<CutRequest>,
) -> Response {
    let sound = match body.sound {
        None => AskSound::ByRule,
        Some(None) => AskSound::Follow,
        Some(Some(pid)) => AskSound::Hold(pid),
    };
    let ask = Ask {
        source: body.source,
        sound,
    };
    let playlist = match ask.source {
        None if sound == AskSound::ByRule => {
            return (StatusCode::BAD_REQUEST, "name a source or a sound").into_response();
        }
        // #360: only while a sharer is connected.
        Some(PROGRAM_SHARE_ID) if !state.program_bus.share().status().is_source() => {
            return (StatusCode::NOT_FOUND, "nobody shares a screen").into_response();
        }
        Some(PROGRAM_SHARE_ID | PROGRAM_BLANK_ID) => None,
        source => source,
    };
    for pid in playlist.into_iter().chain(body.sound.flatten()) {
        if let Some(refusal) = unknown_playlist(&state, pid).await {
            return refusal;
        }
    }
    let bus = &state.program_bus;
    let status = match switch_program(&state.pool, bus, ask).await {
        Ok(status) => status,
        Err(SourceError::Refused(refusal)) => {
            let body = CutRefusedBody {
                reason: refusal.reason(),
                error: refusal.message(),
            };
            return (StatusCode::CONFLICT, Json(body)).into_response();
        }
        Err(SourceError::Store(e)) => {
            warn!(%e, ?ask, "program cut: nothing was cut");
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
    };
    let refused = cut_refused(&state).await;
    let item = on_air_item(&state).await;
    Json(ProgramResponse::new(bus, status, refused, item)).into_response()
}

/// The query of `GET /api/v1/program/trace` (#147), as text: parsed by
/// `TraceAnswer::build`, so a refusal never repeats what was sent.
#[derive(Debug, Deserialize)]
pub struct TraceQuery {
    pub from_utc_ms: Option<String>,
    pub to_utc_ms: Option<String>,
}

/// `GET /api/v1/program/trace?from_utc_ms=&to_utc_ms=` (#147): the
/// `SP-program` sender's per-boundary records whose submit returned in the
/// window (`playback::program_trace::TraceAnswer`, compact rows). `to`
/// defaults to now, `from` to 2 min before `to`; a window over 2 min ends 2
/// min after `from` (`clamped`). `400` with a fixed text for a value that is
/// not an integer, or a `from` after its `to`. Reads a snapshot of the ring:
/// never waits for the sender.
pub async fn get_program_trace(
    State(state): State<AppState>,
    Query(query): Query<TraceQuery>,
) -> Response {
    let now_ms = utc_now_100ns().div_euclid(10_000);
    let from = query.from_utc_ms.as_deref();
    let to = query.to_utc_ms.as_deref();
    match TraceAnswer::build(state.program_bus.trace(), from, to, now_ms) {
        Ok(answer) => Json(answer).into_response(),
        Err(refusal) => (StatusCode::BAD_REQUEST, refusal).into_response(),
    }
}

#[cfg(test)]
#[path = "program_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "program_tests_burn.rs"]
mod tests_burn;
#[cfg(test)]
#[path = "program_tests_max.rs"]
mod tests_max;
#[cfg(test)]
#[path = "program_tests_ndi.rs"]
mod tests_ndi;
#[cfg(test)]
#[path = "program_tests_outputs.rs"]
mod tests_outputs;
#[cfg(test)]
#[path = "program_tests_quiesce.rs"]
mod tests_quiesce;
#[cfg(test)]
#[path = "program_tests_share.rs"]
mod tests_share;
#[cfg(test)]
#[path = "program_tests_switch.rs"]
mod tests_switch;
#[cfg(test)]
#[path = "program_tests_trace.rs"]
mod tests_trace;
