//! #233: the ASIO output's decisions, pure (the worker `asio_out.rs` and the
//! Windows glue `asio_win.rs` only act on them).
//!
//! - Reopen backoff 2 / 10 / 30 / 60 / 60 … s after a failed open or a close;
//!   a run of 60 s resets it, so a reset after a long run waits 2 s (some
//!   virtual drivers stay busy for seconds after a release).
//! - A close: a reset request (or a buffer-size change, which is answered 0
//!   so the driver then asks a reset — iemmixer never resizes live), a rate
//!   change of 1 Hz or more (Dante Controller re-clocked the card; a rate
//!   under 1 Hz, or ASE_NoClock, is a lost clock: `lost_clock`), or no
//!   callback for 2 s from a driver that ticked (a vanished driver: a DVS
//!   crash or reinstall; iemmixer `reset.rs` STALL).
//! - A driver that opens and does not tick gives no clock (DVS not running,
//!   no Dante PTP clock): no close, no reset, no backoff — the output waits
//!   for it from 2 s after the open and the driver is opened again every
//!   60 s (`clock_step`; the owner's ruling, #233, 8.10.2026).
//! - A driver that ticks at a rate far from the one it reports (PP's Waves
//!   SoundGrid with its network off: 44 100 Hz reported, ~2.9 % more taken)
//!   is no usable clock either: [`RateWatch`] compares the frames the card
//!   took with the clock over windows of at least 10 s, and over 1 % off
//!   the output waits calmly, reason `clock_off_rate` (the owner's ruling,
//!   #229, 9.11.2026; the main session's option H).
//! - asioMessage replies: iemmixer `telemetry.rs:79-99`.
//! - The driver's rate, buffer and sample type are read, never set: the rate
//!   is admitted (8–384 kHz) and noted when it is not the network's; a
//!   buffer over a third of a grid slot is noted (lane 2's envelope: the
//!   servo's per-block latency saws by one callback period).

use serde::{Deserialize, Serialize};
use sp_core::audio_outputs::OutputType;

use crate::dante_guard::leg::NoPlace;
use crate::playback::asrc_servo::{
    LATE_EDGE_100NS, SLOT_100NS, frames_from_100ns, frames_to_100ns,
};
use crate::playback::pacer::AUDIO_LEAD_SLOTS;

pub const BACKOFF_S: [i64; 4] = [2, 10, 30, 60];
/// A run this long resets the backoff (60 s).
pub const STABLE_RUN_100NS: i64 = 600_000_000;
/// No callback for this long while running: the driver is gone (2 s).
pub const STALL_100NS: i64 = 20_000_000;
/// No callback this long after an open: the driver gives no clock (a DVS
/// that is not running, no Dante PTP clock on its network), and the output
/// waits for it, calmly (2 s; the owner's ruling, #233, 8.10.2026).
pub const NO_CLOCK_100NS: i64 = 20_000_000;
/// Still no callback this long after an open: the driver is closed and
/// opened again at once, every 60 s for as long as it gives no clock (no
/// backoff: a fixed, slow cadence).
pub const NO_CLOCK_REOPEN_100NS: i64 = 600_000_000;
/// The worker steps at least this often (driver messages, 10 ms).
pub const POLL_100NS: i64 = 100_000;
pub const MIN_RATE: f64 = 8_000.0;
pub const MAX_RATE: f64 = 384_000.0;
/// A driver buffer longer than 1/this s is noted: a third of a grid slot.
pub const BUFFER_NOTE_PER_S: u64 = 90;

/// The wait before the next open after `failures` failed opens or closes in
/// a row (at least the first step).
pub fn backoff_100ns(failures: u32) -> i64 {
    let i = (failures.max(1) as usize - 1).min(BACKOFF_S.len() - 1);
    BACKOFF_S[i] * 10_000_000
}

/// The wait before the next look at a network adapter that gives a Dante
/// output no address ([`Reason::looks_again`], #382): 2 s, every time.
pub const LOOK_AGAIN_100NS: i64 = 20_000_000;

/// The wait before the next try at a driver the output before this one still
/// fades out on ([`Reason::Held`], #289): 50 ms, a claim inside this process.
pub const HELD_AGAIN_100NS: i64 = 500_000;
/// So many such tries (2 s; that output lets go within 1 s), then every
/// [`LOOK_AGAIN_100NS`]: something else of ours keeps the driver.
pub const HELD_TRIES: u32 = 40;

/// The failure count after a close of an output that ran `ran_100ns`.
pub fn failures_after_close(failures: u32, ran_100ns: i64) -> u32 {
    if ran_100ns >= STABLE_RUN_100NS {
        1
    } else {
        failures.saturating_add(1)
    }
}

/// Why an ASIO output is not running. Serialized whole on the ASIO host's
/// pipe (`audio_host::protocol`, a typed decode).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    NotFound {
        present: Vec<String>,
    },
    Busy(String),
    Refused(String),
    Failed(String),
    Reset,
    RateChanged(u32),
    Stalled,
    WindowsOnly,
    /// Another output of this process still holds the driver (a rebuilt
    /// entry's predecessor releasing it, `asio_hold`).
    Held,
    /// A driver callback never returned: the driver is parked until the
    /// process ends (`asio_win`), no open can succeed.
    Parked,
    /// The driver opened but gives no clock (no callback since the open):
    /// e.g. DVS is not running, or its network has no Dante PTP clock. A
    /// calm wait, never a fault ([`clock_step`]).
    NoClock,
    /// The driver ticks, but the card takes audio more than 1 % off the
    /// rate it reports ([`RateWatch`]): no usable clock, a calm wait like
    /// [`Reason::NoClock`] (#229, 9.11.2026).
    ClockOffRate,
    /// The ASIO host process (`sp-audio-host.exe`, which runs every ASIO
    /// output since #233's spawn finding) is not running or not reachable:
    /// why (its exe is missing, it did not start, it ended). SongPlayer
    /// starts it again after the backoff.
    HostDown(String),
    /// #382: the network adapter a Dante output names gives it no address
    /// now. A calm wait ([`Reason::looks_again`]).
    Place(NoPlace),
    /// #382: that adapter holds another address than the one the output ran
    /// on: it starts again on the new one.
    AddressChanged,
}

impl Reason {
    /// #382: a wait for the network adapter, no fault: the next look comes
    /// after [`LOOK_AGAIN_100NS`] whatever came before, the backoff does not
    /// grow, and one reason is one WARN.
    pub fn looks_again(&self) -> bool {
        matches!(self, Self::Place(_) | Self::AddressChanged)
    }

    /// A stable code (the dashboard maps it to Slovak).
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound { .. } => "not_found",
            Self::Busy(_) => "busy",
            Self::Refused(_) => "refused",
            Self::Failed(_) => "failed",
            Self::Reset => "reset",
            Self::RateChanged(0) => "clock_lost",
            Self::RateChanged(_) => "rate_changed",
            Self::Stalled => "stalled",
            Self::WindowsOnly => "windows_only",
            Self::Held => "held",
            Self::Parked => "parked",
            Self::NoClock => "no_clock",
            Self::ClockOffRate => "clock_off_rate",
            Self::HostDown(_) => "host_down",
            Self::Place(why) => why.code(),
            Self::AddressChanged => "address_changed",
        }
    }

    /// The server's text (English, like every API reason).
    pub fn text(&self) -> String {
        match self {
            Self::NotFound { present } if present.is_empty() => {
                "the driver is not registered (present: none)".into()
            }
            Self::NotFound { present } => format!(
                "the driver is not registered (present: {})",
                present.join(", ")
            ),
            Self::Busy(e) => {
                format!("the driver refused to start (in use by another program?): {e}")
            }
            Self::Refused(e) | Self::Failed(e) => e.clone(),
            Self::HostDown(why) => format!("the ASIO host process (sp-audio-host) is not running: {why}"),
            Self::Place(why) => why.text(),
            Self::AddressChanged => "the network adapter holds another IPv4 address: the output starts again on it".into(),
            Self::Reset => "the driver asked for a reset".into(),
            Self::RateChanged(0) => "the driver lost its clock (no rate)".into(),
            Self::RateChanged(r) => format!("the driver's rate changed to {r} Hz"),
            Self::Stalled => "no callback from the driver for 2 s".into(),
            Self::WindowsOnly => "ASIO runs on Windows only".into(),
            Self::Held => "another SongPlayer output still holds the driver (the output this one replaces is releasing it)".into(),
            Self::Parked => "a driver callback did not return for 1 s: the driver is parked until SongPlayer restarts".into(),
            Self::NoClock => "the driver gives no clock (no callback since it opened): e.g. Dante Virtual Soundcard is not running, or there is no Dante PTP clock".into(),
            Self::ClockOffRate => "the card takes audio more than 1 % off the rate its driver reports: no usable clock (e.g. Waves SoundGrid with its network off)".into(),
        }
    }
}

/// What the driver said since the last poll (counted by its callbacks).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DeviceEvents {
    pub reset: bool,
    pub resync: bool,
    pub buffer_size_change: bool,
    pub latencies_changed: bool,
    /// The last rate `sampleRateDidChange` reported (under 1 Hz: a lost
    /// clock, `lost_clock`).
    pub rate_changed: Option<f64>,
    pub overloads: u64,
    /// Buffer switches since the output started (monotonic).
    pub callbacks: u64,
    /// The longest time between two buffer switches since the last poll,
    /// 100 ns (0 when none came after another).
    pub callback_gap_max_100ns: i64,
    /// Buffer switches that came [`GapKind::Late`] after the one before,
    /// since the output started (monotonic).
    pub late_callbacks: u64,
    /// Buffer switches that came [`GapKind::Fast`] after the one before (a
    /// catch-up burst), since the output started (monotonic).
    pub fast_callbacks: u64,
    /// The named network adapter holds another address (a Dante device's,
    /// #382).
    pub address_changed: bool,
}

/// Whether the events close an output opened at `opened_rate`.
pub fn close_reason(ev: &DeviceEvents, opened_rate: f64) -> Option<Reason> {
    if ev.reset || ev.buffer_size_change {
        return Some(Reason::Reset);
    }
    if ev.address_changed {
        return Some(Reason::AddressChanged);
    }
    match ev.rate_changed {
        Some(r) if (r - opened_rate).abs() >= 1.0 => Some(rate_change(r)),
        _ => None,
    }
}

/// What a running output's driver does about its clock, at one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockStep {
    /// It ticks (a stall is the stall watch's, as before).
    Ticking,
    /// It ticks after a wait for its clock: the output runs (one INFO).
    ClockArrived,
    /// No callback yet, nothing to do now.
    Quiet,
    /// No callback [`NO_CLOCK_100NS`] after the open: the output waits for
    /// its clock, the driver kept open (one WARN per wait).
    StartsWaiting,
    /// No callback [`NO_CLOCK_REOPEN_100NS`] after the open: closed and
    /// opened again at once (a DEBUG; no reset, no backoff).
    Reopen,
}

/// The clock decision of a running output whose driver ticked `ticks` times
/// (the worker passes the frames the card took since the priming: callbacks
/// before it, a burst at the open, are no clock), whose first block
/// `primed` the ring or not, since it opened `since_open_100ns` ago,
/// `waiting` for its clock or not (the owner's ruling, #233, 8.10.2026: a
/// driver that opens and does not tick is a calm, visible wait, never a
/// fault loop). A tick before the priming while waiting (a burst at a
/// reopen) is no clock (review rounds 9-10); before the priming of a first
/// open it is a tick.
pub fn clock_step(ticks: u64, primed: bool, waiting: bool, since_open_100ns: i64) -> ClockStep {
    if ticks > 0 {
        return match (waiting, primed) {
            (false, _) => ClockStep::Ticking,
            (true, true) => ClockStep::ClockArrived,
            (true, false) => ClockStep::Quiet,
        };
    }
    if since_open_100ns >= NO_CLOCK_REOPEN_100NS {
        ClockStep::Reopen
    } else if since_open_100ns >= NO_CLOCK_100NS && !waiting {
        ClockStep::StartsWaiting
    } else {
        ClockStep::Quiet
    }
}

/// A rate window lasts at least this long (10 s; #229).
pub const RATE_WINDOW_100NS: i64 = 100_000_000;
/// ... and at least this many driver buffers: the consumed count moves in
/// whole buffers, so one buffer stays under 0.2 % of a window.
pub const RATE_WINDOW_BUFFERS: i64 = 500;
/// A card more than this far off its reported rate is no usable clock (1 %;
/// a healthy card is within ±300 ppm, PP's SoundGrid offline ~29 000 ppm).
pub const OFF_RATE_PPM: f64 = 10_000.0;
/// Off-rate windows in a row before a PLAYING output stops for it.
pub const OFF_RATE_STRIKES_PLAYING: u32 = 2;
/// A gap in the card's callbacks longer than this (or than
/// [`RATE_GAP_PERIODS`] of its buffers) starts the rate windows again: the
/// frames a stalled driver never took are no rate (review round 2).
pub const RATE_GAP_MIN_100NS: i64 = 1_000_000;
/// ... in buffer periods.
pub const RATE_GAP_PERIODS: i64 = 3;

/// The longest gap in a card's callbacks its rate windows read through:
/// 100 ms, or three of its buffers when that is longer.
pub fn rate_gap_limit_100ns(buffer_frames: u32, rate: f64) -> i64 {
    let periods = frames_to_100ns(RATE_GAP_PERIODS * i64::from(buffer_frames), rate);
    periods.max(RATE_GAP_MIN_100NS)
}

/// A run's rate windows start once its card took a quarter second of
/// audio since the run's tick base: the open's first callbacks (a burst)
/// never weigh in a window.
pub const RATE_SETTLE_PER_S: f64 = 4.0;

/// Whether `ticks` frames at `rate` are enough to start the rate windows
/// ([`RATE_SETTLE_PER_S`]).
pub fn rate_settled(ticks: u64, rate: f64) -> bool {
    ticks as f64 * RATE_SETTLE_PER_S >= rate
}

/// The length of a rate window of a driver with `buffer_frames` at `rate`.
pub fn rate_window_100ns(buffer_frames: u32, rate: f64) -> i64 {
    let buffers = frames_to_100ns(RATE_WINDOW_BUFFERS * i64::from(buffer_frames), rate);
    buffers.max(RATE_WINDOW_100NS)
}

/// How far `frames` taken over `span_100ns` are off `rate`, ppm (positive:
/// the card takes more than its rate).
pub fn consumed_ppm(frames: u64, span_100ns: i64, rate: f64) -> f64 {
    let taken_hz = frames as f64 * 1e7 / span_100ns as f64;
    (taken_hz / rate - 1.0) * 1e6
}

/// What a [`RateWatch`] step found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RateStep {
    /// A window runs (or an off window waits for the next one).
    Measuring,
    /// A window closed within [`OFF_RATE_PPM`].
    Plausible,
    /// `strikes` windows in a row closed beyond it.
    OffRate { ppm: f64 },
}

/// The card's consumed rate against its reported one, over back-to-back
/// windows of [`rate_window_100ns`] (#229). The worker starts it once the
/// driver ticks; a clock read that goes back starts the window again.
#[derive(Clone, Copy, Debug, Default)]
pub struct RateWatch {
    from: Option<(u64, i64)>,
    strikes: u32,
    /// The card's consumed count when it last moved, and when.
    moved: Option<(u64, i64)>,
}

impl RateWatch {
    /// Follow the card's consumed count at every step: a gap in its
    /// callbacks over [`rate_gap_limit_100ns`] (a driver stall) starts the
    /// windows and the strikes again, so a stall across a window's edge
    /// never reads as two windows off (review round 2).
    pub fn track(&mut self, consumed: u64, now_100ns: i64, (rate, buffer_frames): (f64, u32)) {
        match self.moved {
            Some((frames, _)) if frames == consumed => {}
            Some((_, at)) if now_100ns - at > rate_gap_limit_100ns(buffer_frames, rate) => {
                self.from = None;
                self.strikes = 0;
                self.moved = Some((consumed, now_100ns));
            }
            _ => self.moved = Some((consumed, now_100ns)),
        }
    }

    /// The card took `consumed` frames (since its start) by `now_100ns`,
    /// its driver at `(rate, buffer_frames)`; `strikes` off windows in a
    /// row make the verdict.
    pub fn step(
        &mut self,
        consumed: u64,
        now_100ns: i64,
        (rate, buffer_frames): (f64, u32),
        strikes: u32,
    ) -> RateStep {
        let Some((from_frames, from_100ns)) = self.from else {
            self.from = Some((consumed, now_100ns));
            return RateStep::Measuring;
        };
        let span = now_100ns - from_100ns;
        if span < 0 {
            self.from = Some((consumed, now_100ns));
            return RateStep::Measuring;
        }
        if span < rate_window_100ns(buffer_frames, rate) {
            return RateStep::Measuring;
        }
        self.from = Some((consumed, now_100ns));
        let ppm = consumed_ppm(consumed.saturating_sub(from_frames), span, rate);
        if ppm.abs() <= OFF_RATE_PPM {
            self.strikes = 0;
            return RateStep::Plausible;
        }
        self.strikes += 1;
        if self.strikes >= strikes {
            RateStep::OffRate { ppm }
        } else {
            RateStep::Measuring
        }
    }
}

/// No callback for [`STALL_100NS`].
#[derive(Debug, Default)]
pub struct StallWatch {
    last: Option<(u64, i64)>,
}

impl StallWatch {
    /// `callbacks` (monotonic) read at `now_100ns`: whether none came for
    /// [`STALL_100NS`].
    pub fn stalled(&mut self, callbacks: u64, now_100ns: i64) -> bool {
        match self.last {
            Some((count, since)) if count == callbacks => now_100ns - since >= STALL_100NS,
            _ => {
                self.last = Some((callbacks, now_100ns));
                false
            }
        }
    }
}

/// How a buffer switch came after the one before, against the driver's
/// buffer period (#233: PP's SoundGrid pops; the callback timing names
/// when the driver itself was late).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapKind {
    /// Under a quarter of a period: a catch-up burst.
    Fast,
    Normal,
    /// Over two periods: the driver called back late (the card may have
    /// played on without a buffer from this output).
    Late,
}

/// The kind of a gap of `gap_100ns` between two buffer switches of a
/// driver whose buffer lasts `period_100ns`: over two periods late, under a
/// quarter fast, both bounds themselves normal.
pub fn callback_gap_kind(gap_100ns: i64, period_100ns: i64) -> GapKind {
    if gap_100ns > 2 * period_100ns {
        GapKind::Late
    } else if 4 * gap_100ns < period_100ns {
        GapKind::Fast
    } else {
        GapKind::Normal
    }
}

/// The ASIO driver-to-host message selectors (asio.h `kAsio…`, azo-sys
/// `MessageSelector`).
pub mod selector {
    pub const SELECTOR_SUPPORTED: i32 = 1;
    pub const ENGINE_VERSION: i32 = 2;
    pub const RESET_REQUEST: i32 = 3;
    pub const BUFFER_SIZE_CHANGE: i32 = 4;
    pub const RESYNC_REQUEST: i32 = 5;
    pub const LATENCIES_CHANGED: i32 = 6;
    pub const SUPPORTS_TIME_INFO: i32 = 7;
    pub const SUPPORTS_TIME_CODE: i32 = 8;
    pub const OVERLOAD: i32 = 15;
}

/// The host's answer to `asioMessage` (iemmixer `telemetry.rs:79-99`): it
/// supports resets (by reopening), resyncs and time info; it never resizes
/// buffers live, so a size change is answered 0.
pub fn reply(sel: i32, value: i32) -> i32 {
    use selector::*;
    match sel {
        SELECTOR_SUPPORTED => i32::from(matches!(
            value,
            ENGINE_VERSION
                | RESET_REQUEST
                | BUFFER_SIZE_CHANGE
                | RESYNC_REQUEST
                | LATENCIES_CHANGED
                | SUPPORTS_TIME_INFO
                | OVERLOAD
        )),
        ENGINE_VERSION => 2,
        RESET_REQUEST | RESYNC_REQUEST | LATENCIES_CHANGED | SUPPORTS_TIME_INFO => 1,
        _ => 0,
    }
}

/// What a reported rate stands for: a lost clock under 1 Hz, else the new
/// rate (rounded).
fn rate_change(rate: f64) -> Reason {
    if lost_clock(rate) {
        Reason::RateChanged(0)
    } else {
        Reason::RateChanged(rate.round() as u32)
    }
}

/// HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND): a registry key that does not
/// exist.
pub const HRESULT_FILE_NOT_FOUND: i32 = 0x8007_0002_u32 as i32;
/// HRESULT_FROM_WIN32(ERROR_PATH_NOT_FOUND): a registry path that does not
/// exist.
pub const HRESULT_PATH_NOT_FOUND: i32 = 0x8007_0003_u32 as i32;

/// #233 release review: a failed read of `HKLM\SOFTWARE\ASIO` that only
/// says the key is absent (no ASIO driver was ever installed) is an empty
/// driver list; any other failure (access denied, a broken hive) is an error
/// `GET /api/v1/audio/asio-drivers` answers with a 500, never an empty list
/// the dashboard would read as "no driver on this box".
pub fn registry_key_absent(hresult: i32) -> bool {
    hresult == HRESULT_FILE_NOT_FOUND || hresult == HRESULT_PATH_NOT_FOUND
}

/// ASIO's ASE_NoClock (asio.h): the driver has no clock.
pub const ASE_NO_CLOCK: i32 = -995;

/// Under 1 Hz a driver has no clock (0 Hz, a fraction): the ONE lost-clock
/// predicate of a report (`close_reason`) and of a read (`admit_rate`).
pub fn lost_clock(rate: f64) -> bool {
    rate.abs() < 1.0
}

/// What a failed `getSampleRate` stands for when it is one of ASIO's own
/// codes: ASE_NoClock is a lost clock; `None` leaves any other error to the
/// glue (`asio_win`, which only calls this).
pub fn sample_rate_error(code: i32) -> Option<Reason> {
    (code == ASE_NO_CLOCK).then_some(Reason::RateChanged(0))
}

/// The driver's rate, as the output follows it (never set). Under 1 Hz the
/// driver has no clock: a lost clock, the same reason a report under 1 Hz
/// closes a run with (#233 review rounds 3-4).
pub fn admit_rate(rate: f64) -> Result<u32, Reason> {
    if lost_clock(rate) {
        return Err(Reason::RateChanged(0));
    }
    if rate.is_finite() && (MIN_RATE..=MAX_RATE).contains(&rate) {
        Ok(rate.round() as u32)
    } else {
        Err(Reason::Refused(format!("the driver reports {rate} Hz")))
    }
}

/// The status note of a driver off the network's rate (a WARN once).
pub fn rate_note(driver_rate: u32, network: u32) -> Option<String> {
    (driver_rate != network)
        .then(|| format!("the driver runs at {driver_rate} Hz, the network at {network} Hz"))
}

/// The rate note of an output of `kind`: a Dante device takes the program's
/// 48 kHz by design and dlink converts to the network, so it has none.
pub fn output_rate_note(kind: OutputType, driver_rate: u32, network: u32) -> Option<String> {
    (kind != OutputType::Dante)
        .then(|| rate_note(driver_rate, network))
        .flatten()
}

/// The status note of a driver buffer over a third of a grid slot: the
/// servo's per-block latency saws by one callback period (lane 2's
/// envelope: ≤ 512 frames at 48 kHz, ≤ 1024 at 96 kHz). Such a buffer
/// (42.7 ms: 2048 at 48 kHz, 4096 at 96 kHz) also leaves the late block's
/// silence no room when a block comes at its boundary, without the slot of
/// lead (the screen share): in the closed loop 2 false silences in 900 s.
pub fn buffer_note(buffer_frames: u32, rate: u32) -> Option<String> {
    (u64::from(buffer_frames) * BUFFER_NOTE_PER_S > u64::from(rate)).then(|| {
        format!(
            "the driver's buffer of {buffer_frames} frames ({:.1} ms) is over a third of a grid \
             slot (11.1 ms): the drift servo may re-centre often",
            f64::from(buffer_frames) * 1_000.0 / f64::from(rate)
        )
    })
}

/// The ring's capacity, frames: the target latency, the most a late output
/// lags over it (`asrc_servo::LATE_EDGE_100NS`) and the slot a block is
/// handed ahead (#289), + one block's output.
pub fn ring_capacity_frames(rate: f64, target_100ns: i64, max_block_frames: usize) -> usize {
    let span_100ns = target_100ns + LATE_EDGE_100NS + AUDIO_LEAD_SLOTS * SLOT_100NS;
    frames_from_100ns(span_100ns, rate).max(0) as usize + max_block_frames
}

/// #289 step 3: how long before the ring could fail the card's next
/// callback the worker makes silence for a block that has not come (2 ms: a
/// timer wake's lateness and its own work). Under the 10 ms poll: the worker
/// asks to be woken for it ([`conceal_wait_100ns`]).
pub const CONCEAL_GUARD_100NS: i64 = 20_000;
/// How far past that the silence reaches: 5 ms, so the first piece carries
/// the splice's whole fade out. A block that comes then waits behind it.
pub const CONCEAL_STEP_100NS: i64 = 50_000;
/// The worker's shortest wait for that wake: the ring only moves at the
/// card's callbacks, a shorter one would spin.
pub const CONCEAL_MIN_WAIT_100NS: i64 = 5_000;

/// The ring's low mark, frames: one callback, which may come at once, and
/// the guard.
fn conceal_mark_frames(buffer_frames: u32, rate: f64) -> usize {
    buffer_frames as usize + frames_from_100ns(CONCEAL_GUARD_100NS, rate) as usize
}

/// The silence to put behind a ring of `ring_frames` whose next block has
/// not come: 0 above the low mark.
pub fn conceal_frames(ring_frames: usize, buffer_frames: u32, rate: f64) -> usize {
    let mark = conceal_mark_frames(buffer_frames, rate);
    if ring_frames > mark {
        return 0;
    }
    mark - ring_frames + frames_from_100ns(CONCEAL_STEP_100NS, rate) as usize
}

/// How long a worker whose ring holds `ring_frames` may wait for a block:
/// until the low mark, at most a poll.
pub fn conceal_wait_100ns(ring_frames: usize, buffer_frames: u32, rate: f64) -> i64 {
    let left = ring_frames.saturating_sub(conceal_mark_frames(buffer_frames, rate));
    frames_to_100ns(left as i64, rate).clamp(CONCEAL_MIN_WAIT_100NS, POLL_100NS)
}

/// How long before it was too late a block came, 100 ns: the frames in
/// front of the card less the one callback that may come at once.
pub fn ring_margin_100ns(ring_frames: usize, buffer_frames: u32, rate: f64) -> i64 {
    frames_to_100ns(ring_frames as i64 - i64::from(buffer_frames), rate)
}

/// #289 step 0: a device's own output latency, ms — what it adds after the
/// worker hands it a frame (`AsioDevice::output_latency_frames`: an ASIO
/// driver's `getLatencies` output, dlink's whole TX path for Dante), at the
/// rate the worker writes.
pub fn device_latency_ms(latency_frames: u32, rate: f64) -> f64 {
    f64::from(latency_frames) * 1_000.0 / rate
}

/// An ASIO output's latency, ms: the servo's (ring + splice + hand-off), the
/// resampler's delay, the driver's output latency. 0 (unknown) until the
/// servo measured its first window: its latency reads 0 until then.
pub fn asio_latency_ms(
    servo_latency_ms: f64,
    asrc_delay_frames: usize,
    driver_latency_frames: u32,
    rate: f64,
) -> f64 {
    if servo_latency_ms == 0.0 {
        return 0.0;
    }
    servo_latency_ms
        + (asrc_delay_frames as f64 + f64::from(driver_latency_frames)) * 1_000.0 / rate
}

#[cfg(test)]
#[path = "asio_state_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "asio_state_tests_rate.rs"]
mod tests_rate;
