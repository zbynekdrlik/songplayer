//! #233: an ASIO output's status as `GET /api/v1/program` shows it
//! (`outputs[i].asio`), a child module of `asio_out.rs` (its 1000-line
//! cap).

use serde::Serialize;

use super::LateCallback;
use crate::playback::asio_loop::LoopStatus;
use crate::playback::audio_out::output_margin::MarginStatus;

/// `outputs[i].asio`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AsioStatus {
    pub driver: String,
    /// 0-based (the dashboard shows them 1-based).
    pub channels: [u32; 2],
    pub driver_rate: u32,
    pub buffer_frames: u32,
    pub out_channels: u32,
    /// The driver's sample type (`AsioSample::name`), "" before the first open.
    pub sample_type: &'static str,
    /// The correction applied to the resampler.
    pub ppm: f64,
    /// The card's rate against the program wall (the regression).
    pub rate_ppm: f64,
    pub locked: bool,
    /// The output's latency from the boundary, ms (`asio_latency_ms`; 0
    /// until the servo measured its first window, and while waiting).
    pub latency_ms: f64,
    /// #289 step 0: the device's own output latency, ms (`device_latency_ms`:
    /// the driver's, or dlink's TX path), from its last open and re-read on
    /// `kAsioLatenciesChanged`; `None` before the first open.
    pub device_latency_ms: Option<f64>,
    /// #289 step 4: the delay the output holds, from the stamp, ms; `None`
    /// while an entry from before still counts the old way
    /// (`asio_out_delay.rs`).
    pub stamp_delay_ms: Option<f64>,
    /// The least `delay_ms` the open device can play, ms (a shorter one plays
    /// at this); `None` before the first open.
    pub min_delay_ms: Option<f64>,
    /// The servo's last window: the offset the resampler's ratio drains,
    /// ms — the latency less the target (positive = later; 0 while waiting).
    pub offset_ms: f64,
    /// The seconds the drain still needs (`None` inside the calm zone, and
    /// while waiting).
    pub slew_eta_s: Option<f64>,
    /// Callbacks that found the ring short, since the output was built.
    pub underruns: u64,
    /// #289 step 3: the times the next block had not come when the ring was
    /// about to run dry, since the output was built: each is one silence
    /// under fades, a fault.
    pub late_blocks: u64,
    /// Blocks that came with under 5 ms left before that
    /// (`output_margin::THIN_MARGIN_100NS`), since the output was built.
    pub thin_margins: u64,
    /// How early the blocks came over the last minute, µs (`None` before
    /// the first after the priming); shown as `outputs[i].margin_us`.
    #[serde(skip)]
    pub margin_us: Option<MarginStatus>,
    /// Closes (a reset, a rate change, a stall) since the output was built.
    pub resets: u64,
    /// Hard re-centres (a fade, then silence inserted or audio skipped: a
    /// program boundary was missing, a delayed output played more than 4
    /// slots early, or one more than 11 slots late) and the boundaries missing
    /// on a late or delayed output (faded over, nothing inserted), since the
    /// output was built: faults. An open's priming is none.
    pub hard_recentres: u64,
    /// The last hard re-centre, since the output was built.
    pub last_hard_recentre: Option<HardRecentre>,
    /// Frames the ring had no room for, since the output was built.
    pub overflows: u64,
    /// The driver's `kAsioOverload` messages, since the output was built.
    pub overloads: u64,
    /// While waiting: the seconds to the next open (None for a parked
    /// driver, which is never reopened, or for one waiting for its clock —
    /// `no_clock` or `clock_off_rate`, the driver open, reopened each
    /// minute on its own).
    pub retry_in_s: Option<f64>,
    /// While waiting: the reason's stable code (`Reason::code`).
    pub reason_code: Option<&'static str>,
    /// The times the driver, giving no clock for 60 s after an open
    /// (`Reason::NoClock`) or a card found off its rate
    /// (`Reason::ClockOffRate`, #229), was closed and opened again, since
    /// the output was built: a calm wait, neither a reset nor a fault.
    pub clock_waits: u64,
    /// The driver's resync requests (`kAsioResyncRequest`: its sample
    /// position jumped), since the output was built: counted only (the
    /// servo and the driver run on; #233 measures them first).
    pub resyncs: u64,
    /// The longest time between two buffer switches since the output was
    /// built, ms (`asio_out_events.rs`).
    pub callback_gap_max_ms: f64,
    /// Buffer switches over two buffer periods after the one before, and
    /// under a quarter of one (a catch-up burst), since the output was built.
    pub late_callbacks: u64,
    pub fast_callbacks: u64,
    /// The last late buffer switch and how long ago (to line up with a pop).
    pub last_late_callback: Option<LateCallback>,
    /// The loop check (`asio_loop.rs`, an entry with `asio.loop_check`):
    /// what the output sends against what returns on the driver's
    /// inputs; `off` for any other entry.
    #[serde(rename = "loop")]
    pub loop_status: LoopStatus,
}

/// A hard re-centre as the status shows it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct HardRecentre {
    /// `deficit` (a boundary missing, or a delayed output more than 4 slots
    /// early), `excess` (more than 11 slots late) or `missing` (a boundary
    /// missing with enough buffered: 0 ms, only faded over).
    pub cause: &'static str,
    /// Inserted (> 0) or skipped (< 0), ms.
    pub ms: f64,
    /// The block's hand-off lateness (handled − its boundary), ms.
    pub lateness_ms: f64,
    /// How long ago, s (as of the status's last update).
    pub ago_s: f64,
}
