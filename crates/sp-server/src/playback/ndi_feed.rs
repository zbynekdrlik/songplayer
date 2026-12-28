//! #279 P1b + P5: NDI `SP-program`'s pictures (design: #279 comments
//! 6218637444 and 8142563232; plan
//! `docs/superpowers/plans/2026-10-16-gpu-video-path.md` §5.6).
//!
//! The `program-max` thread composes each boundary at its fixed compose
//! phase and reads the FHD target back as UYVA (#388: UYVY + its alpha
//! plane, `program_max_ndi.rs`). [`NdiFeed`] hands those pictures to the
//! `program-output` thread, keyed by their boundary's stamp, which sends
//! each one ONE boundary late with that boundary's audio
//! (`program_output_ndi.rs`, the one-slot delay line): picture and audio
//! move together, the stamps are unchanged, the delay is constant.
//!
//! - [`FeedCore`] (pure) keeps at most [`NDI_FEED_DEPTH`] pictures; over it
//!   the OLDEST goes (`feed_coalesced`). [`FeedCore::take`] removes and
//!   returns one stamp's picture and drops every older one; a picture
//!   pushed after its stamp was served is dropped (`readback_late`).
//! - NDI has no second source. A picture that did not come repeats the last
//!   one, the opaque black before any. [`readback_stale`] (pure) says when
//!   none came for more than [`NDI_FEED_STALE_SLOTS`] boundaries (the
//!   receivers see a standing picture): `ndi.stale`, the
//!   [`READBACK_STALE_REASON`] of `degraded_reason`, and one WARN.
//! - [`NdiFeed`] = the core + the NDI telemetry under ONE short lock per
//!   call: nothing waits on the other thread. It is `MaxOut::ndi`, on
//!   `ProgramBus::max()`; `GET /api/v1/program` serves [`NdiStatus`] as
//!   `ndi`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use sp_core::genlock::{GENLOCK_GRID_FPS, grid_index_100ns};

use crate::playback::frame_buf::{PerSize, SharedFrame};
use crate::playback::ndi_discover::{DiscoverStatus, NdiDiscover};
use crate::playback::ndi_runtime::run::RuntimeStatus;
use crate::playback::program_max::Window;

/// How many read-back pictures wait for the `program-output` thread; over
/// it the oldest goes.
pub const NDI_FEED_DEPTH: usize = 3;

/// How far (grid slots, 1 s) the feed's newest picture may lag a boundary
/// before the readback counts as stale ([`readback_stale`]).
pub const NDI_FEED_STALE_SLOTS: i64 = 30;

/// At most one log line of the readback going stale or coming back per this
/// much timeline (100 ns; 5 s).
pub const NDI_STALE_LOG_EVERY_100NS: i64 = 50_000_000;

/// `GET /api/v1/program` → `degraded_reason` while the readback is stale:
/// NDI `SP-program` stands on its last picture.
pub const READBACK_STALE_REASON: &str =
    "SP-program's picture does not come back from the graphics card";

/// How many late readbacks `ndi.readback_late_events` keeps (the newest).
pub const NDI_LATE_EVENTS: usize = 32;

/// The constant UYVY black: one pixel pair `U Y0 V Y1` of BT.709
/// limited-range black, what the GPU's pass makes of the cleared target.
pub const UYVY_BLACK_PAIR: [u8; 4] = [128, 16, 128, 16];

/// The bytes of a `width`×`height` UYVA picture (#388; NDI SDK "Frame
/// types", 4:2:2:4): the UYVY plane (`height` rows of `width · 2` bytes),
/// then the alpha plane (one byte a pixel).
pub fn uyva_len(width: u32, height: u32) -> usize {
    width as usize * height as usize * 3
}

/// #388: a `width`×`height` UYVA black (`width / 2` UYVY black pairs a row,
/// `height` rows, then the alpha plane, all 255): the standby black is
/// opaque.
pub fn black_uyva(width: u32, height: u32) -> Vec<u8> {
    let pairs = (width / 2) as usize * height as usize;
    let mut black = UYVY_BLACK_PAIR.repeat(pairs);
    black.resize(uyva_len(width, height), 255);
    black
}

/// The UYVA black, built once for a size and handed out by `Arc` clone (a
/// different size builds it again): every boundary that needs it sends the
/// same allocation (`frame_buf::PerSize`, the NV12 black's cache).
#[derive(Debug, Default)]
pub struct BlackUyva(PerSize);

impl BlackUyva {
    pub fn get(&mut self, width: u32, height: u32) -> SharedFrame {
        self.0.get(width, height, black_uyva)
    }
}

/// What a push did with its picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pushed {
    /// Kept for its take.
    Kept,
    /// Kept; the oldest picture went to make room (`feed_coalesced`).
    Coalesced,
    /// Its stamp was already served: dropped (`readback_late`).
    Late,
}

/// The feed's pictures, keyed by stamp (pure).
#[derive(Debug, Default)]
pub struct FeedCore {
    pictures: BTreeMap<i64, SharedFrame>,
    /// The stamp the last take served.
    served: Option<i64>,
    /// When the last take ran, µs on the caller's clock (`NdiFeed`'s
    /// epoch): a late picture's `late_us` is measured from it.
    served_at_us: i64,
    /// The stamp of the last picture KEPT (pushes come in stamp order; a
    /// late one never entered the feed, so it proves no fresh readback).
    newest: Option<i64>,
    coalesced: u64,
    late: u64,
    /// The last [`NDI_LATE_EVENTS`] late pictures: (their stamp, the stamp
    /// served before they came, µs from that take to their push).
    late_events: VecDeque<(i64, i64, i64)>,
}

impl FeedCore {
    /// The `program-max` thread read boundary `stamp_100ns` back (tests:
    /// no clock, every push at 0 µs).
    #[cfg(test)]
    pub fn push(&mut self, stamp_100ns: i64, picture: SharedFrame) -> Pushed {
        self.push_at(stamp_100ns, picture, 0)
    }

    /// The `program-max` thread read boundary `stamp_100ns` back at
    /// `now_us` (the clock `take_at` reads).
    pub fn push_at(&mut self, stamp_100ns: i64, picture: SharedFrame, now_us: i64) -> Pushed {
        if let Some(served) = self.served.filter(|&served| stamp_100ns <= served) {
            self.late += 1;
            if self.late_events.len() == NDI_LATE_EVENTS {
                self.late_events.pop_front();
            }
            self.late_events
                .push_back((stamp_100ns, served, now_us - self.served_at_us));
            return Pushed::Late;
        }
        self.newest = Some(stamp_100ns);
        self.pictures.insert(stamp_100ns, picture);
        if self.pictures.len() > NDI_FEED_DEPTH {
            self.pictures.pop_first();
            self.coalesced += 1;
            return Pushed::Coalesced;
        }
        Pushed::Kept
    }

    /// The `program-output` thread sends boundary `stamp_100ns` (tests: no
    /// clock, every take at 0 µs).
    #[cfg(test)]
    pub fn take(&mut self, stamp_100ns: i64) -> Option<SharedFrame> {
        self.take_at(stamp_100ns, 0)
    }

    /// The `program-output` thread sends boundary `stamp_100ns` at
    /// `now_us`: its picture, if it came; every older one goes with it.
    pub fn take_at(&mut self, stamp_100ns: i64, now_us: i64) -> Option<SharedFrame> {
        self.served = Some(stamp_100ns);
        self.served_at_us = now_us;
        let mut kept = self.pictures.split_off(&stamp_100ns);
        let picture = kept.remove(&stamp_100ns);
        self.pictures = kept;
        picture
    }

    /// The stamp of the newest picture kept (served since or not): a
    /// readback that only ever arrives late leaves it behind, so it counts
    /// as stale.
    pub fn newest(&self) -> Option<i64> {
        self.newest
    }

    /// The late pictures kept, oldest first, as `ndi.readback_late_events`.
    pub fn late_events(&self) -> Vec<LateEvent> {
        self.late_events
            .iter()
            .map(|&(stamp, served, late_us)| LateEvent::of(stamp, served, late_us))
            .collect()
    }
}

/// One picture read back after its boundary was sent (`ndi.readback_late_events`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct LateEvent {
    /// The late boundary, ms: its internal stamp / 10 000. `program/trace`'s
    /// `wire_100ns` is on this line until a fleet date step (#224); after one
    /// the trace is N slots away from it.
    pub utc_ms: i64,
    /// Grid slots from it to the boundary served before it came (0: it
    /// lost the race to its own boundary's take).
    pub behind_slots: i64,
    /// µs from the take of the boundary served before it came to its push:
    /// with `behind_slots` 0, how late the readback was against its own
    /// boundary's send (#279: a few hundred µs late, or a stall).
    pub late_us: i64,
}

impl LateEvent {
    fn of(stamp_100ns: i64, served_100ns: i64, late_us: i64) -> Self {
        Self {
            late_us,
            utc_ms: stamp_100ns / 10_000,
            behind_slots: grid_index_100ns(served_100ns, GENLOCK_GRID_FPS)
                - grid_index_100ns(stamp_100ns, GENLOCK_GRID_FPS),
        }
    }
}

/// Whether NDI stands on one picture at boundary `b_100ns`: the `newest`
/// picture read back is more than [`NDI_FEED_STALE_SLOTS`] grid slots behind
/// it (a readback that keeps arriving late, too: a late picture is never
/// kept); before any picture, counted from the `first` boundary served.
pub fn readback_stale(newest: Option<i64>, first: i64, b_100ns: i64) -> bool {
    let since = newest.unwrap_or(first);
    grid_index_100ns(b_100ns, GENLOCK_GRID_FPS) - grid_index_100ns(since, GENLOCK_GRID_FPS)
        > NDI_FEED_STALE_SLOTS
}

/// The NDI delay, in grid slots: a boundary's picture is read back after it
/// was offered, so it goes out one boundary later.
pub const NDI_DELAY_SLOTS: u32 = 1;

/// #407: the FourCC on the wire: `UYVA` with the alpha (#388), `UYVY` while
/// the measurement switch is off (`ProgramItem::ndi_alpha`).
pub fn wire_fourcc(alpha: bool) -> &'static str {
    if alpha { "UYVA" } else { "UYVY" }
}

/// `GET /api/v1/program` → `ndi` (#279 P1b).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NdiStatus {
    /// [`NDI_DELAY_SLOTS`].
    pub delay_slots: u32,
    /// `UYVA` (#388), or `UYVY` while the alpha switch is off (#407).
    pub fourcc: &'static str,
    /// No picture came back for more than [`NDI_FEED_STALE_SLOTS`]
    /// boundaries: the receivers see a standing picture.
    pub stale: bool,
    /// Boundaries sent with the last picture (or the black before any):
    /// the readback of that boundary had not come.
    pub repeats: u64,
    /// Pictures read back after their boundary was sent: dropped.
    pub readback_late: u64,
    /// The last [`NDI_LATE_EVENTS`] of them, oldest first.
    pub readback_late_events: Vec<LateEvent>,
    /// Pictures dropped because [`NDI_FEED_DEPTH`] newer ones waited.
    pub feed_coalesced: u64,
    /// The p99 over the last `MAX_STAT_WINDOW` (900) readbacks, µs: the map
    /// and the row copy of the UYVY staging texture; and the UYVY pass's
    /// own part of those composes' draw (`ComposeStats::uyvy_us`). A Black
    /// boundary's constant black is no readback: it adds to neither.
    pub readback_us_p99: u64,
    pub uyvy_us_p99: u64,
    /// #305 item 3: whether the network lists `SP-program`.
    pub discoverable: DiscoverStatus,
    /// #357: the `ndi-runtime` supervisor (`null` without the NDI SDK).
    pub runtime: Option<RuntimeStatus>,
}

/// #357: the `ndi-runtime` supervisor's state now.
#[cfg_attr(test, mutants::skip)] // the cell is set only with the NDI runtime: `None` in every test
fn runtime_status() -> Option<RuntimeStatus> {
    crate::playback::ndi_runtime::run::installed().map(|ndi| ndi.control.status())
}

/// The box's monotonic clock in µs, the one both threads read for a late
/// picture's `late_us` (#279 gate 2).
#[cfg_attr(test, mutants::skip)] // a clock read; the arithmetic on it is tested with injected instants
fn now_us() -> i64 {
    crate::audio_host::mono::mono_100ns() / 10
}

/// The feed and the NDI telemetry, under one lock. The p99 windows are
/// MAX's (`program_max::Window`, the last `MAX_STAT_WINDOW`).
#[derive(Default)]
struct FeedState {
    core: FeedCore,
    /// The first boundary the `program-output` thread served.
    first: Option<i64>,
    /// The readback was stale at the last boundary served.
    stale: bool,
    repeats: u64,
    readback: Window,
    uyvy: Window,
}

/// The hand-off of NDI's read-back pictures and NDI's telemetry
/// (`MaxOut::ndi`).
#[derive(Default)]
pub struct NdiFeed {
    state: Mutex<FeedState>,
    /// #305 item 3: `SP-program`'s discoverability (`ndi_discover.rs`).
    pub discover: Arc<NdiDiscover>,
}

impl NdiFeed {
    fn lock(&self) -> MutexGuard<'_, FeedState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The `program-max` thread: boundary `stamp_100ns`'s picture.
    pub fn push(&self, stamp_100ns: i64, picture: SharedFrame) -> Pushed {
        self.push_at(stamp_100ns, picture, now_us())
    }

    /// `push` at `now_us` on the box's monotonic clock (`now_us`; tests).
    pub fn push_at(&self, stamp_100ns: i64, picture: SharedFrame, now_us: i64) -> Pushed {
        self.lock().core.push_at(stamp_100ns, picture, now_us)
    }

    /// The `program-output` thread: boundary `stamp_100ns`'s picture, if it
    /// came (every older one goes).
    pub fn take(&self, stamp_100ns: i64) -> Option<SharedFrame> {
        self.take_at(stamp_100ns, now_us())
    }

    /// `take` at `now_us` on the box's monotonic clock (`now_us`; tests).
    pub fn take_at(&self, stamp_100ns: i64, now_us: i64) -> Option<SharedFrame> {
        self.lock().core.take_at(stamp_100ns, now_us)
    }

    /// The `program-max` thread: one readback's map + copy and the UYVY
    /// pass's part of its compose, µs (`None`: not measured).
    pub fn record_readback(&self, readback_us: u64, uyvy_us: Option<u64>) {
        let mut state = self.lock();
        state.readback.push(readback_us);
        if let Some(us) = uyvy_us {
            state.uyvy.push(us);
        }
    }

    /// The `program-output` thread served boundary `stamp_100ns`; it
    /// `repeated` a picture. Whether the readback is stale now
    /// ([`readback_stale`]).
    pub fn record_boundary(&self, stamp_100ns: i64, repeated: bool) -> bool {
        let mut state = self.lock();
        let first = *state.first.get_or_insert(stamp_100ns);
        state.stale = readback_stale(state.core.newest(), first, stamp_100ns);
        state.repeats += u64::from(repeated);
        state.stale
    }

    /// The stamp of the newest picture kept (tests: what was read back).
    #[cfg(test)]
    pub fn newest_stamp(&self) -> Option<i64> {
        self.lock().core.newest()
    }

    /// Whether the readback was stale at the last boundary served.
    pub fn stale(&self) -> bool {
        self.lock().stale
    }

    /// The `ndi` block. The windows are copied under the lock and sorted
    /// after it.
    pub fn status(&self) -> NdiStatus {
        let (stale, counts, windows, late_events) = {
            let state = self.lock();
            (
                state.stale,
                [state.repeats, state.core.late, state.core.coalesced],
                (state.readback.clone(), state.uyvy.clone()),
                state.core.late_events(),
            )
        };
        let [repeats, readback_late, feed_coalesced] = counts;
        NdiStatus {
            delay_slots: NDI_DELAY_SLOTS,
            fourcc: wire_fourcc(true),
            stale,
            repeats,
            readback_late,
            readback_late_events: late_events,
            feed_coalesced,
            readback_us_p99: windows.0.p99(),
            uyvy_us_p99: windows.1.p99(),
            discoverable: self.discover.status(),
            runtime: runtime_status(),
        }
    }
}

#[cfg(test)]
#[path = "ndi_feed_tests.rs"]
mod tests;
