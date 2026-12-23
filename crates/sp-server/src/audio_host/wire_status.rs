//! #233: an ASIO output's status as the host's pipe carries it. The host
//! reads its output's [`AsioSnapshot`] (`AsioOut::snapshot`, the worker's
//! own) and sends it as a [`WireSnapshot`]; SongPlayer turns it back into the
//! same snapshot (`AsioOut::apply_remote`), so `GET /api/v1/program` and the
//! dashboard read what they always read.
//!
//! The snapshot's fixed words (`&'static str`) are read back against their
//! known sets: the state (an unknown one reads "waiting"), the driver's
//! sample type (an unknown one reads ""), a hard re-centre's cause (typed,
//! [`WireCause`]); the reason's code is the decoded reason's own
//! (`Reason::code`). Every float is sent finite (a non-finite one as 0):
//! JSON has no NaN, serde_json would write `null` and the typed decode would
//! refuse the whole frame.
//!
//! #233 review: the host's output also sends its START ERROR (a worker that
//! could not be spawned, or panicked: `RunGuard` names it). SongPlayer sets
//! it as its own output's start error, so `RunningOutput::start_failed`
//! rebuilds the output — a new worker in the host — instead of showing it
//! "running" with frozen figures for good.

use serde::{Deserialize, Serialize};

use crate::playback::asio_format::AsioSample;
use crate::playback::asio_loop::{LoopEvent, LoopStatus};
use crate::playback::asio_out::{AsioSnapshot, AsioStatus, HardRecentre, LateCallback};
use crate::playback::asio_state::Reason;
use crate::playback::asrc_servo::Recentre;
use crate::playback::audio_out::output_margin::MarginStatus;
use crate::playback::audio_out::{STATE_DISABLED, STATE_OPENING, STATE_RUNNING, STATE_WAITING};

/// `AsioSnapshot` on the pipe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireSnapshot {
    pub state: String,
    pub reason: Option<Reason>,
    pub status: WireStatus,
    pub blocks_sent: u64,
    pub blocks_dropped: u64,
    /// The host's worker could not start or stopped on a panic: why.
    pub start_error: Option<String>,
}

/// `AsioStatus` on the pipe (its fields, the fixed words as text).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireStatus {
    pub driver: String,
    pub channels: [u32; 2],
    pub driver_rate: u32,
    pub buffer_frames: u32,
    pub out_channels: u32,
    pub sample_type: String,
    pub ppm: f64,
    pub rate_ppm: f64,
    pub locked: bool,
    pub latency_ms: f64,
    /// #289 step 0; none from a host that predates it.
    #[serde(default)]
    pub device_latency_ms: Option<f64>,
    /// #289 step 4.
    pub stamp_delay_ms: Option<f64>,
    pub min_delay_ms: Option<f64>,
    pub offset_ms: f64,
    pub slew_eta_s: Option<f64>,
    pub underruns: u64,
    /// #289 step 3.
    pub late_blocks: u64,
    pub thin_margins: u64,
    pub margin_us: Option<MarginStatus>,
    pub resets: u64,
    pub hard_recentres: u64,
    pub last_hard_recentre: Option<WireHard>,
    pub overflows: u64,
    pub overloads: u64,
    pub retry_in_s: Option<f64>,
    pub clock_waits: u64,
    pub resyncs: u64,
    pub callback_gap_max_ms: f64,
    pub late_callbacks: u64,
    pub fast_callbacks: u64,
    pub last_late_callback: Option<LateCallback>,
    /// The loop check (`asio_loop.rs`), typed as it is (its words are
    /// enums); off from a host that predates it.
    #[serde(default)]
    pub loop_status: LoopStatus,
}

/// `HardRecentre` on the pipe.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireHard {
    pub cause: WireCause,
    pub ms: f64,
    pub lateness_ms: f64,
    pub ago_s: f64,
}

/// A hard re-centre's cause (`Recentre::as_str`), typed on the pipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireCause {
    Prime,
    Deficit,
    Excess,
    Missing,
}

/// Every sample type a driver can run (`AsioSample`), to read its name back.
const SAMPLES: [AsioSample; 8] = [
    AsioSample::Int16,
    AsioSample::Int24,
    AsioSample::Int32,
    AsioSample::Float32,
    AsioSample::Int32In16,
    AsioSample::Int32In18,
    AsioSample::Int32In20,
    AsioSample::Int32In24,
];

/// Every output state (`audio_out::STATE_*`).
const STATES: [&str; 4] = [STATE_RUNNING, STATE_OPENING, STATE_WAITING, STATE_DISABLED];

/// `x`, or 0 when it is not finite (JSON has no NaN).
pub fn finite(x: f64) -> f64 {
    if x.is_finite() { x } else { 0.0 }
}

/// The loop check's status with every figure finite (JSON has no NaN).
pub fn finite_loop(s: &LoopStatus) -> LoopStatus {
    let event = |e: &LoopEvent| LoopEvent {
        ago_s: finite(e.ago_s),
        ..*e
    };
    LoopStatus {
        gain_db: s.gain_db.map(|g| g.map(finite)),
        checked_s: finite(s.checked_s),
        blind_s: finite(s.blind_s),
        last_event: s.last_event.as_ref().map(event),
        recent: s.recent.iter().map(event).collect(),
        ..s.clone()
    }
}

/// The known state named `s`; an unknown one reads waiting.
pub fn known_state(s: &str) -> &'static str {
    STATES
        .into_iter()
        .find(|k| *k == s)
        .unwrap_or(STATE_WAITING)
}

/// The known sample type named `s`; an unknown one reads "".
pub fn known_sample(s: &str) -> &'static str {
    SAMPLES
        .into_iter()
        .map(AsioSample::name)
        .find(|n| *n == s)
        .unwrap_or("")
}

impl WireCause {
    fn of(word: &str) -> Self {
        match word {
            "prime" => Self::Prime,
            "excess" => Self::Excess,
            "missing" => Self::Missing,
            _ => Self::Deficit,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Prime => Recentre::Prime.as_str(),
            Self::Deficit => Recentre::Deficit.as_str(),
            Self::Excess => Recentre::Excess.as_str(),
            Self::Missing => Recentre::Missing.as_str(),
        }
    }
}

impl WireSnapshot {
    /// The host's output as it reads now: its snapshot and its start error.
    pub fn of(s: &AsioSnapshot, start_error: Option<String>) -> Self {
        let t = &s.status;
        Self {
            state: s.state.to_string(),
            reason: s.reason.clone(),
            blocks_sent: s.blocks_sent,
            blocks_dropped: s.blocks_dropped,
            start_error,
            status: WireStatus {
                driver: t.driver.clone(),
                channels: t.channels,
                driver_rate: t.driver_rate,
                buffer_frames: t.buffer_frames,
                out_channels: t.out_channels,
                sample_type: t.sample_type.to_string(),
                ppm: finite(t.ppm),
                rate_ppm: finite(t.rate_ppm),
                locked: t.locked,
                latency_ms: finite(t.latency_ms),
                device_latency_ms: t.device_latency_ms.map(finite),
                stamp_delay_ms: t.stamp_delay_ms.map(finite),
                min_delay_ms: t.min_delay_ms.map(finite),
                offset_ms: finite(t.offset_ms),
                slew_eta_s: t.slew_eta_s.map(finite),
                underruns: t.underruns,
                late_blocks: t.late_blocks,
                thin_margins: t.thin_margins,
                margin_us: t.margin_us,
                resets: t.resets,
                hard_recentres: t.hard_recentres,
                last_hard_recentre: t.last_hard_recentre.map(|h| WireHard {
                    cause: WireCause::of(h.cause),
                    ms: finite(h.ms),
                    lateness_ms: finite(h.lateness_ms),
                    ago_s: finite(h.ago_s),
                }),
                overflows: t.overflows,
                overloads: t.overloads,
                retry_in_s: t.retry_in_s.map(finite),
                clock_waits: t.clock_waits,
                resyncs: t.resyncs,
                callback_gap_max_ms: finite(t.callback_gap_max_ms),
                late_callbacks: t.late_callbacks,
                fast_callbacks: t.fast_callbacks,
                last_late_callback: t.last_late_callback.map(|l| LateCallback {
                    gap_ms: finite(l.gap_ms),
                    ago_s: finite(l.ago_s),
                }),
                loop_status: finite_loop(&t.loop_status),
            },
        }
    }
}

impl WireSnapshot {
    /// The snapshot the host read (the reason's code from the reason); the
    /// start error is read from its own field.
    pub fn into_snapshot(self) -> AsioSnapshot {
        let t = self.status;
        let reason_code = self.reason.as_ref().map(Reason::code);
        AsioSnapshot {
            state: known_state(&self.state),
            reason: self.reason,
            blocks_sent: self.blocks_sent,
            blocks_dropped: self.blocks_dropped,
            status: AsioStatus {
                driver: t.driver,
                channels: t.channels,
                driver_rate: t.driver_rate,
                buffer_frames: t.buffer_frames,
                out_channels: t.out_channels,
                sample_type: known_sample(&t.sample_type),
                ppm: t.ppm,
                rate_ppm: t.rate_ppm,
                locked: t.locked,
                latency_ms: t.latency_ms,
                device_latency_ms: t.device_latency_ms,
                stamp_delay_ms: t.stamp_delay_ms,
                min_delay_ms: t.min_delay_ms,
                offset_ms: t.offset_ms,
                slew_eta_s: t.slew_eta_s,
                underruns: t.underruns,
                late_blocks: t.late_blocks,
                thin_margins: t.thin_margins,
                margin_us: t.margin_us,
                resets: t.resets,
                hard_recentres: t.hard_recentres,
                last_hard_recentre: t.last_hard_recentre.map(|h| HardRecentre {
                    cause: h.cause.word(),
                    ms: h.ms,
                    lateness_ms: h.lateness_ms,
                    ago_s: h.ago_s,
                }),
                overflows: t.overflows,
                overloads: t.overloads,
                retry_in_s: t.retry_in_s,
                reason_code,
                clock_waits: t.clock_waits,
                resyncs: t.resyncs,
                callback_gap_max_ms: t.callback_gap_max_ms,
                late_callbacks: t.late_callbacks,
                fast_callbacks: t.fast_callbacks,
                last_late_callback: t.last_late_callback,
                loop_status: t.loop_status,
            },
        }
    }
}

#[cfg(test)]
#[path = "wire_status_tests.rs"]
mod tests;
