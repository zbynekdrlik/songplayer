//! #272: Arena's arrivals from wall-bridge's engine on the same PC
//! (`GET /api/arrivals`, engine 0.2.34) — a child module of
//! `program_max_arena.rs`.
//!
//! One request a second on a tokio task, never on the `program-max` thread;
//! [`RETRY_ABSENT`] apart while no engine answers (a PC without wall-bridge).
//! Each entry is a window: the picture came at most `late_max_us` before
//! `qpc`. An engine that does not say so is not used (0.2.32 told some
//! pictures 4–5 ms late as `exact`). Only a sender of Arena's own output counts:
//! an engine that reads `SP-program-MAX` itself would hand us our sends.
//!
//! The instants are QueryPerformanceCounter ticks, the counter this process
//! reads too (`audio_host::mono`), so they are placed against `Instant` by
//! one direct read of both ([`Anchor`]), not through `qpc_now` and the round
//! trip: half a round trip of error, another at every answer, would move the
//! grid each second. `qpc_now` only proves it is the same counter.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::sync::broadcast;

use super::{Arrival, Engine, MaxOut};
use crate::audio_host::mono::mono_100ns;

/// wall-bridge's engine on this PC.
pub const ARRIVALS_URL: &str = "http://127.0.0.1:8930/api/arrivals";
/// How Resolume Arena names its Spout outputs (`Arena - Screen 2`).
pub const ARENA_SENDER: &str = "Arena - ";
/// Between two requests, and while no engine that has arrivals is there.
pub const POLL_EVERY: Duration = Duration::from_secs(1);
pub const RETRY_ABSENT: Duration = Duration::from_secs(5);
/// A request's whole time.
pub const ANSWER_WITHIN: Duration = Duration::from_millis(500);
/// How far outside the request `qpc_now` may lie: 1 ms, in 100 ns.
const SAME_COUNTER_100NS: i64 = 10_000;
/// The most bytes an answer may hold; 128 pictures take ~10 KiB.
const ANSWER_BYTES: usize = 256 * 1024;

/// `GET /api/arrivals`.
#[derive(Debug, Deserialize)]
struct Answer {
    sender: Option<String>,
    qpc_hz: i64,
    qpc_now: i64,
    arrivals: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    qpc: i64,
    late_max_us: Option<u64>,
}

/// One instant on both clocks: `Instant`, and the PC's counter in 100 ns.
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    at: Instant,
    mono: i64,
}

impl Anchor {
    /// The tightest of eight reads: a preempted one is not taken.
    fn read(mut clock: impl FnMut() -> (Instant, i64, Instant)) -> Self {
        let (mut at, mut mono, mut end) = clock();
        for _ in 1..8 {
            let next = clock();
            if next.2 - next.0 < end - at {
                (at, mono, end) = next;
            }
        }
        Self { at, mono }
    }

    /// The `Instant` of the counter's `mono` (100 ns); `None` past what one
    /// can hold.
    fn instant(&self, mono: i64) -> Option<Instant> {
        let ns = (i128::from(mono) - i128::from(self.mono)) * 100;
        let away = Duration::from_nanos(u64::try_from(ns.unsigned_abs()).ok()?);
        if ns.is_negative() {
            self.at.checked_sub(away)
        } else {
            self.at.checked_add(away)
        }
    }
}

/// A counter value of `hz` ticks a second, in 100 ns; `None` past `i64`.
fn ticks_100ns(ticks: i64, hz: i64) -> Option<i64> {
    i64::try_from(i128::from(ticks) * 10_000_000 / i128::from(hz)).ok()
}

/// Arena's arrivals in `body`, the answer to a request that ran over
/// `asked` (its start and end on this PC's counter, 100 ns).
fn arrivals(body: &[u8], asked: (i64, i64), anchor: Anchor) -> Result<Vec<Arrival>, Engine> {
    let answer: Answer = serde_json::from_slice(body).map_err(|_| Engine::BadAnswer)?;
    if !answer.sender.is_some_and(|s| s.starts_with(ARENA_SENDER)) {
        return Err(Engine::OtherSender);
    }
    if answer.qpc_hz <= 0 {
        return Err(Engine::BadAnswer);
    }
    let now = ticks_100ns(answer.qpc_now, answer.qpc_hz).ok_or(Engine::BadAnswer)?;
    if now < asked.0 - SAME_COUNTER_100NS || now > asked.1 + SAME_COUNTER_100NS {
        return Err(Engine::BadAnswer);
    }
    let mut told = Vec::new();
    for entry in answer.arrivals.iter().filter(|a| a.qpc <= answer.qpc_now) {
        let late = Duration::from_micros(entry.late_max_us.ok_or(Engine::Old)?);
        let at = ticks_100ns(entry.qpc, answer.qpc_hz).and_then(|qpc| anchor.instant(qpc));
        told.extend(at.map(|at| Arrival { at, late }));
    }
    Ok(told)
}

/// One request.
async fn ask(http: &reqwest::Client, url: &str, anchor: Anchor) -> Result<Vec<Arrival>, Engine> {
    let from = mono_100ns();
    let mut answer = http
        .get(url)
        .send()
        .await
        .map_err(|_| Engine::Unreachable)?;
    if answer.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(Engine::Old);
    }
    if !answer.status().is_success() {
        return Err(Engine::BadAnswer);
    }
    let mut body = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(|_| Engine::Unreachable)? {
        if body.len() + part.len() > ANSWER_BYTES {
            return Err(Engine::BadAnswer);
        }
        body.extend_from_slice(&part);
    }
    arrivals(&body, (from, mono_100ns()), anchor)
}

/// The wait after an answer.
fn wait_after(engine: Engine) -> Duration {
    match engine {
        Engine::Unreachable | Engine::Old => RETRY_ABSENT,
        _ => POLL_EVERY,
    }
}

/// Ask `url` until shutdown, while MAX is on.
async fn run(max: Arc<MaxOut>, url: String, mut shutdown: broadcast::Receiver<()>) {
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(ANSWER_WITHIN)
        .build()
        .expect("the arrivals client builds from static options");
    let anchor = Anchor::read(|| (Instant::now(), mono_100ns(), Instant::now()));
    loop {
        let mut engine = Engine::NotAsked;
        if max.enabled() {
            engine = match ask(&http, &url, anchor).await {
                Ok(arrivals) => {
                    max.arena.heard(&arrivals);
                    Engine::Ok
                }
                Err(why) => {
                    max.arena.silent(why);
                    why
                }
            };
        }
        tokio::select! {
            _ = shutdown.recv() => break,
            _ = tokio::time::sleep(wait_after(engine)) => {}
        }
    }
}

/// Start asking the engine on this PC. `mutants::skip`: the spawn alone
/// (Windows' `start_max` calls it); `run` is tested against a server.
#[cfg_attr(test, mutants::skip)]
pub fn start(max: Arc<MaxOut>, shutdown: &broadcast::Sender<()>) {
    tokio::spawn(run(max, ARRIVALS_URL.to_string(), shutdown.subscribe()));
}

#[cfg(test)]
#[path = "program_max_arena_poll_tests.rs"]
mod tests;
