//! The program's VBAN audio output (#210, B2 of EPIC #174). Design record:
//! #210 comment 5846308506 (Approach 1).
//!
//! lv1 takes the program audio as VBAN (FOH over Dante since #257). The
//! `SP-program` sender thread (`program_output.rs`) hands each submitted
//! pair's audio block (a forwarded source block, a mixed block or the
//! standby silence) to the outputs' fan-out (`audio_out.rs`, #233), which
//! pushes it into every VBAN output's [`VbanOut::push`] right BEFORE its NDI
//! submit, so the video side of its own boundary never delays it (#210). The
//! hand-off is a bounded, never-blocking queue: over its bound
//! ([`VBAN_QUEUE_BOUND`], plus the slots a delay holds) the OLDEST block is
//! dropped and counted. A dedicated thread per output ([`run_vban_loop`])
//! encodes each block in its destination's format (`vban_packet.rs`; at
//! 48 kHz INT24, 8 packets of 200 frames) and sends packet `k` of the
//! boundary `B` at `B + first + offset(k)`, so the block's first sample leaves
//! the PC at `B` + the entry's `delay_ms` (`vban_timing.rs`, #289 step 4: the
//! converter's delay and the splice's hold are inside it). It paces on its own
//! [`WallClock`](crate::playback::wallclock::WallClock), ticked
//! once per grid boundary like the program wall ([`WallVbanClock`]) — also
//! while nothing is sent, so its anchor never goes stale — and the
//! on-time packets go out one every 4.1667 ms (48 kHz INT24; #233: one every
//! 1 / (30 · packets per block) s per destination), one wait each, never as a burst.
//! A block that arrives after its first packet is due (a program fill after
//! the 3-slot grace, a real stall) sends its past-due packets back-to-back and
//! counts each as a late send. The frame counter grows by exactly 1 per packet
//! across cuts and standby.
//!
//! A fleet date step (#224 part 2): the walls relabel, so the program's
//! timeline moves only by the remainder r (≤ one slot, or a residue hold of
//! at most ~4 ms) and VBAN never sees the whole slots N. VBAN has no timecode:
//! its receiver paces by arrival, so a jump of r would still send r of audio
//! at once, and a hold would leave a gap. Its clock
//! ([`WallVbanClock::slewing`], policy [`RemainderSlew`], in `vban_clock.rs`)
//! therefore neither jumps nor stops at the follow: it owes the movement and
//! pays it back at [`VBAN_SLEW_PPM`], so every packet interval of FOH's
//! 48 kHz INT24 stays within 4.1667 ms ± 100 ppm — no burst, no gap, no
//! drop, no crossfade. (#233: the slew pays in whole 100 ns steps, so a
//! destination with a shorter packet interval — a higher rate or FLOAT32 —
//! gets a larger share per step, up to ~±250 ppm at 192 kHz.)
//! (`slew_owed_us` on the status, signed).
//!
//! #233: one `VbanOut` per VBAN entry of the output list (`audio_out_task.rs`
//! builds it from the entry, resolves its target and spawns its thread): its
//! own format ([`VbanFormat`]: rate index, sample type, packet geometry), rate
//! converter (`vban_rate.rs`, bypassed at 48 kHz), delay (the queue bound
//! grows with it, [`queue_bound`]) and ONE target.
//! The outputs task re-resolves its DNS every [`VBAN_RESOLVE_EVERY`]; a
//! target whose re-resolve fails keeps its last good address. Telemetry is
//! [`VbanStatus`], served under `outputs[i].vban` on `GET /api/v1/program`.

use std::collections::VecDeque;
use std::io;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use sp_core::audio_outputs::{OutputEntry, VbanDest, effective_rate};
use sp_core::config::DEFAULT_VBAN_STREAM_NAME;
use tracing::{info, warn};

use crate::playback::asrc_servo::BASE_LATENCY_100NS;
use crate::playback::audio_out::output_margin::{HandOffs, MarginStatus};
use crate::playback::audio_out_block::ProgramBlock;
use crate::playback::audio_out_queue::{BlockQueue, RunGuard, lock};
use crate::playback::loop_stats::percentile_ceil;
use crate::playback::program_output_timing::utc_label;
use crate::playback::vban_packet::{
    VBAN_STREAM_NAME_LEN, VbanEncoder, VbanFormat, empty_packets, packet_send_at_in,
    stream_name_bytes,
};
use crate::playback::vban_rate::VbanRateConverter;
use crate::playback::vban_stall::{VbanLateEvent, VbanStallLog, VbanStallWarn};
// #224 part 2: VBAN's (and the screen share's) wall clock and VBAN's slew live
// in `vban_clock.rs` (review round 1: this file neared the 1000-line cap).
pub use crate::playback::vban_clock::{RemainderSlew, VBAN_SLEW_PPM, WallVbanClock, sleep_until};

/// Queue bound: the program queue's own bound — a full program catch-up (8
/// slots) plus the block behind it, with one to spare.
pub const VBAN_QUEUE_BOUND: usize = crate::playback::program_bus::PROGRAM_QUEUE_BOUND;

/// #233: one grid slot in 100 ns (a literal: `UNITS_PER_SECOND /
/// GENLOCK_GRID_FPS`, pinned by `the_queue_holds_the_delay`).
pub const SLOT_100NS: u64 = 333_333;

/// #233: the queue bound of an output that holds `delay_100ns` over the two
/// slots every output had (#289): the program queue's bound plus the slots
/// that is.
pub fn queue_bound(delay_100ns: i64) -> usize {
    VBAN_QUEUE_BOUND + (delay_100ns.max(0) as u64).div_ceil(SLOT_100NS) as usize
}

/// #233 release review: the name of an output's VBAN thread, `vban-<id>`
/// (it was `vban-output` for every destination).
pub fn vban_thread_name(id: &str) -> String {
    format!("vban-{id}")
}

/// #233: `host:port` of a destination (the target's spec and status label).
pub fn target_spec(dest: &VbanDest) -> String {
    format!("{}:{}", dest.host, dest.port)
}

/// A packet sent more than this after its due time is a late send (2 ms).
pub const VBAN_LATE_100NS: i64 = 20_000;

/// The longest single sleep (#233): 7 slots, so one sleep plus an oversleep
/// of under a slot passes at most 8 boundaries, the wall's tick cap per read
/// (`BoundaryTicker`). A longer wait is slept in steps (`sleep_until`).
pub const VBAN_SLEEP_STEP_100NS: i64 = 2_333_331;

/// The sleeps one packet's wait may take (#233): the longest wait
/// ([`Timing::max_wait_100ns`] of the longest delay) in steps of at most [`VBAN_SLEEP_STEP_100NS`].
pub const VBAN_WAIT_STEPS: usize = 12;
const _: () = assert!(
    VBAN_WAIT_STEPS as i64 * VBAN_SLEEP_STEP_100NS
        >= 6 * SLOT_100NS as i64 + sp_core::audio_delay::MAX_DELAY_MS as i64 * 10_000
);

/// Send intervals kept for the p99 (the last 5 s at 240 packets/s).
pub const VBAN_INTERVAL_WINDOW: usize = 1200;

/// How long the thread waits for a block before it reads its clock and checks
/// for a stop again — 3 slots, under the 8-boundary tick cap per read
/// (`BoundaryTicker`), so an idle wall still ticks once per boundary.
pub const VBAN_IDLE_WAIT: Duration = Duration::from_millis(100);
const _: () = assert!(
    VBAN_IDLE_WAIT.as_nanos() / 100
        < crate::playback::program_output::MAX_TICKS_PER_WAKE as u128 * SLOT_100NS as u128
);

/// How often DNS is re-resolved when the settings did not change.
pub const VBAN_RESOLVE_EVERY: Duration = Duration::from_secs(60);

/// A repeating warning (overflow, substitution, send error) is logged on its
/// first occurrence and then every this many.
pub const VBAN_LOG_EVERY: u64 = 1000;

/// One configured target and what it resolved to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VbanTarget {
    /// The `host:port` entry as configured.
    pub spec: String,
    /// The address packets go to; `None` = never resolved.
    pub addr: Option<SocketAddr>,
    /// The last resolve error (the target may still keep an older address).
    pub error: Option<String>,
}

/// The first IPv4 address (the socket is IPv4).
pub fn pick_ipv4(addrs: impl IntoIterator<Item = SocketAddr>) -> Option<SocketAddr> {
    addrs.into_iter().find(SocketAddr::is_ipv4)
}

/// Resolve one `host:port` with the system resolver to its first IPv4 address.
pub fn system_resolve(spec: &str) -> Result<SocketAddr, String> {
    let addrs = spec.to_socket_addrs().map_err(|e| e.to_string())?;
    pick_ipv4(addrs).ok_or_else(|| "no IPv4 address".to_string())
}

/// Resolve every spec with `resolve`. A spec that fails keeps the address it
/// had in `previous` (a DNS hiccup never silences a working target) and
/// carries the error.
pub fn resolve_targets(
    specs: &[String],
    previous: &[VbanTarget],
    resolve: &mut dyn FnMut(&str) -> Result<SocketAddr, String>,
) -> Vec<VbanTarget> {
    specs
        .iter()
        .map(|spec| match resolve(spec.as_str()) {
            Ok(addr) => VbanTarget {
                spec: spec.clone(),
                addr: Some(addr),
                error: None,
            },
            Err(error) => VbanTarget {
                spec: spec.clone(),
                addr: previous
                    .iter()
                    .find(|t| t.spec == *spec)
                    .and_then(|t| t.addr),
                error: Some(error),
            },
        })
        .collect()
}

/// Re-resolve when the settings changed (the first pass counts as a change),
/// or, while enabled, once [`VBAN_RESOLVE_EVERY`] passed since the last
/// resolve — a disabled output never re-resolves a dead target every minute.
pub fn needs_resolve(changed: bool, enabled: bool, since_last: Option<Duration>) -> bool {
    changed || (enabled && since_last.is_none_or(|d| d >= VBAN_RESOLVE_EVERY))
}

/// A repeating warning is logged on its first occurrence and every
/// [`VBAN_LOG_EVERY`]th.
pub fn should_log(count: u64) -> bool {
    count == 1 || count.is_multiple_of(VBAN_LOG_EVERY)
}

/// The configuration the VBAN thread sends with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VbanConfig {
    pub enabled: bool,
    /// The name on the wire (ASCII, at most 16 characters).
    pub stream_name: String,
    pub name_bytes: [u8; VBAN_STREAM_NAME_LEN],
    pub targets: Vec<VbanTarget>,
}

impl VbanConfig {
    /// #233: the config of one destination over its resolved target.
    pub fn for_dest(dest: &VbanDest, enabled: bool, targets: Vec<VbanTarget>) -> Self {
        Self::named(enabled, &dest.stream_name, targets)
    }

    fn named(enabled: bool, stream_name: &str, targets: Vec<VbanTarget>) -> Self {
        let name_bytes = stream_name_bytes(stream_name);
        let stream_name = name_bytes
            .iter()
            .take_while(|&&b| b != 0)
            .map(|&b| b as char)
            .collect();
        Self {
            enabled,
            stream_name,
            name_bytes,
            targets,
        }
    }

    /// Enabled with at least one resolved target: packets go out.
    pub fn is_active(&self) -> bool {
        self.enabled && self.targets.iter().any(|t| t.addr.is_some())
    }
}

impl Default for VbanConfig {
    /// Disabled, the default stream name, no target.
    fn default() -> Self {
        Self::named(false, DEFAULT_VBAN_STREAM_NAME, Vec::new())
    }
}

/// #233: resolve one destination on the blocking pool (std DNS); a failed
/// re-resolve keeps the last good address (`resolve_targets`).
pub async fn resolve_dest(dest: VbanDest, enabled: bool, previous: Vec<VbanTarget>) -> VbanConfig {
    let joined = tokio::task::spawn_blocking(move || {
        let mut resolve = system_resolve;
        let targets = resolve_targets(&[target_spec(&dest)], &previous, &mut resolve);
        VbanConfig::for_dest(&dest, enabled, targets)
    })
    .await;
    joined.unwrap_or_else(|e| {
        warn!(%e, "vban output: the resolve task failed — output disabled");
        VbanConfig::default()
    })
}

/// A target as served under `vban.targets`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VbanTargetStatus {
    pub target: String,
    pub addr: Option<String>,
    pub error: Option<String>,
}

/// `GET /api/v1/program` → `outputs[i].vban` (#233; #210's top-level `vban`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VbanStatus {
    pub enabled: bool,
    /// The VBAN thread is running (Windows; started by the outputs task).
    pub running: bool,
    pub stream_name: String,
    /// #233: blocks sent (each its packets to the resolved target).
    pub blocks_sent: u64,
    /// Packets sent (each to every resolved target).
    pub packets_sent: u64,
    /// UDP datagrams whose send failed.
    pub send_errors: u64,
    /// Blocks dropped on a full queue (the oldest one each time).
    pub blocks_dropped: u64,
    /// Pairs whose audio was not one program block, sent as silence.
    pub blocks_substituted: u64,
    /// #289 step 3: blocks handed over after their first packet was due (a
    /// gap at the receiver, a fault), and with under 5 ms left before it.
    pub late_blocks: u64,
    pub thin_margins: u64,
    /// How early the blocks were handed over in the last minute, µs; shown
    /// as `outputs[i].margin_us`.
    #[serde(skip)]
    pub margin_us: Option<MarginStatus>,
    /// #289 step 4: holes in the program's boundaries, each sent under a fade
    /// out and in (`vban_timing.rs`): audio is missing, a fault.
    pub gaps: u64,
    /// Packets sent more than 2 ms after their due time.
    pub late_sends: u64,
    /// #210 part 2: the worst packet's lateness (µs, `vban_stall.rs`) over
    /// the last 14 400–28 800 packets sent: 60–120 s of sending at 48 kHz
    /// INT24 (#233: the buckets count packets, so a destination sending more
    /// packets a second covers less time). It does not age while nothing is
    /// sent.
    pub late_max_us: u64,
    /// #210 part 2: the last 32 packets sent more than 5 ms late, oldest
    /// first: `{utc_ms, late_us}`.
    pub late_events: Vec<VbanLateEvent>,
    /// p99 of the last [`VBAN_INTERVAL_WINDOW`] packet-to-packet intervals.
    pub send_interval_p99_us: u64,
    /// `nuFrame` of the last packet sent.
    pub frame_counter: u32,
    /// #224 part 2: the date-step movement VBAN's clock still owes (µs,
    /// signed): r right after a follow (negative after a residue hold), then
    /// toward 0 at [`VBAN_SLEW_PPM`]; 0 otherwise.
    pub slew_owed_us: i64,
    pub targets: Vec<VbanTargetStatus>,
}

#[derive(Clone, Debug, Default)]
struct VbanCounters {
    blocks_sent: u64,
    packets_sent: u64,
    send_errors: u64,
    blocks_substituted: u64,
    gaps: u64,
    late_sends: u64,
    frame_counter: u32,
    intervals_us: VecDeque<u64>,
    slew_owed_us: i64,
    /// #210 part 2: every sent packet's lateness (the ring, the window, the
    /// WARN's rate limit), under the same lock as the counters: one lock
    /// per packet on the real-time thread.
    stalls: VbanStallLog,
}

/// What [`VbanOut::take_timeout`] returned (#233: the outputs' one queue,
/// `audio_out_queue`).
pub use crate::playback::audio_out_queue::Take as VbanTake;

/// The shared VBAN output: the hand-off queue, the current config and the
/// counters. Every method holds a lock for µs only.
pub struct VbanOut {
    /// #233 release review: the entry's id ("" for an output no entry made),
    /// named by the queue's WARN, which runs on the program's thread.
    id: String,
    /// #233: the hand-off queue (bounded by [`queue_bound`] of the delay).
    queue: BlockQueue,
    config: Mutex<Arc<VbanConfig>>,
    stats: Mutex<VbanCounters>,
    /// Set while [`run_vban_loop`] runs.
    running: AtomicBool,
    /// #233: this destination's wire format.
    format: VbanFormat,
    /// #289 step 4: when its packets go out.
    timing: Timing,
    /// #233: why the output's thread could not start (Windows: the UDP bind
    /// or the spawn failed); shown as the output's reason.
    start_error: Mutex<Option<String>>,
    /// #233 release review: what its running thread cannot do (a rate
    /// converter rubato refused: it sends silence); shown as the reason.
    fault: Mutex<Option<String>>,
    /// #289 step 3: its own lock, so the program's audio thread never waits
    /// for the sending thread's counters.
    hand_offs: Mutex<HandOffs>,
}

impl Default for VbanOut {
    fn default() -> Self {
        Self::new()
    }
}

impl VbanOut {
    /// Disabled, no targets, nothing queued; #210's format and two slots.
    pub fn new() -> Self {
        Self::for_destination(VbanFormat::PROGRAM, 66.6666)
    }

    /// #233: an output for one destination's format, its sound leaving
    /// `delay_ms` after the stamp.
    pub fn for_destination(format: VbanFormat, delay_ms: f64) -> Self {
        let timing = Timing::of(delay_ms, format.rate_hz());
        Self {
            id: String::new(),
            queue: BlockQueue::new(queue_bound(timing.delay_100ns - BASE_LATENCY_100NS)),
            config: Mutex::new(Arc::new(VbanConfig::default())),
            stats: Mutex::new(VbanCounters::default()),
            running: AtomicBool::new(false),
            format,
            timing,
            start_error: Mutex::new(None),
            fault: Mutex::new(None),
            hand_offs: Mutex::new(HandOffs::default()),
        }
    }

    /// #233: the output of a VBAN entry at `network_rate`.
    pub fn for_entry(entry: &OutputEntry, network_rate: u32) -> Result<Self, String> {
        let dest = entry
            .vban
            .as_ref()
            .ok_or_else(|| "not a VBAN entry".to_string())?;
        let format = VbanFormat::new(effective_rate(entry.rate, network_rate), dest.format)?;
        Ok(Self {
            id: entry.id.clone(),
            ..Self::for_destination(format, entry.delay_ms)
        })
    }

    /// #233 release review: the entry's id ("" for an output no entry made).
    pub fn id(&self) -> &str {
        &self.id
    }

    /// #233: this destination's wire format.
    pub fn format(&self) -> VbanFormat {
        self.format
    }

    /// #289 step 4: when its packets go out.
    pub fn timing(&self) -> Timing {
        self.timing
    }

    /// #233: the queue's bound.
    pub fn bound(&self) -> usize {
        self.queue.bound()
    }

    /// The VBAN thread is running.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// #233: record why the output's thread could not start.
    pub fn set_start_error(&self, why: String) {
        *lock(&self.start_error) = Some(why);
    }

    /// #233: why the output's thread could not start, if it could not.
    pub fn start_error(&self) -> Option<String> {
        lock(&self.start_error).clone()
    }

    /// #233 release review: record what the running thread cannot do.
    pub fn set_fault(&self, why: String) {
        *lock(&self.fault) = Some(why);
    }

    /// #233 release review: what the running thread cannot do, if anything.
    pub fn fault(&self) -> Option<String> {
        lock(&self.fault).clone()
    }

    /// Hand one block over. Never blocks; over the bound (#233: [`queue_bound`]
    /// of the delay) the oldest block is dropped and counted. #233: a stopped
    /// output (discarded, or shutting down) takes no more blocks.
    pub fn push(&self, block: ProgramBlock) {
        if let Some(n) = self.queue.push(block)
            && should_log(n)
        {
            let cfg = self.config();
            let target = cfg.targets.first().map_or("", |t| t.spec.as_str());
            warn!(
                id = %self.id,
                target,
                blocks_dropped = n,
                bound = self.queue.bound(),
                thread_running = self.is_running(),
                "vban output: queue full — dropped the oldest block (the VBAN thread fell behind, or is not running)"
            );
        }
    }

    /// The next block, waiting at most `wait` for one. Queued blocks are
    /// drained before [`VbanTake::Stopped`].
    pub fn take_timeout(&self, wait: Duration) -> VbanTake {
        self.queue.take_timeout(wait)
    }

    /// Blocks waiting in the queue.
    pub fn queued(&self) -> usize {
        self.queue.queued()
    }

    /// Stop the thread once the queue is drained (process shutdown).
    pub fn stop(&self) {
        self.queue.stop();
    }

    /// #233: stop the thread (a runtime replace or removal): the queued
    /// blocks are dropped and no later push is taken. The ONE block the
    /// thread already holds still goes out, on its OLD schedule (the old
    /// delay and format), next to the rebuilt successor (same host, same
    /// stream name), and its faded tail behind it ([`VbanSender::finish`]). A process shutdown drains
    /// ([`Self::stop`]).
    pub fn discard(&self) {
        self.queue.discard();
    }

    /// Replace the config (the outputs task: a built entry's target, and its
    /// re-resolve every 60 s).
    pub fn set_config(&self, config: VbanConfig) {
        *lock(&self.config) = Arc::new(config);
    }

    /// The current config.
    pub fn config(&self) -> Arc<VbanConfig> {
        lock(&self.config).clone()
    }

    /// #289 step 3: the block of `due_100ns` was handed over at `now_100ns`
    /// (the program's timeline): its margin to its first packet, a late block
    /// once that was already due.
    pub fn note_handed(&self, due_100ns: i64, now_100ns: i64) {
        let first = due_100ns + self.timing.first_100ns;
        let margin = first - now_100ns;
        let mut h = lock(&self.hand_offs);
        h.came(margin);
        if margin < 0 {
            h.note_late();
        }
    }

    /// #233: count one sent block.
    fn record_block(&self) {
        lock(&self.stats).blocks_sent += 1;
    }

    /// #289 step 4: count one hole; returns the total.
    fn record_gap(&self) -> u64 {
        let mut s = lock(&self.stats);
        s.gaps += 1;
        s.gaps
    }

    /// Count one substituted block; returns the total.
    fn record_substituted(&self) -> u64 {
        let mut s = lock(&self.stats);
        s.blocks_substituted += 1;
        s.blocks_substituted
    }

    /// Count one sent packet and fold its lateness into the stall log
    /// (#210 part 2), under ONE lock. Returns the total send errors and the
    /// packet's WARN, if it is to be written.
    fn record_packet(&self, sent: SentPacket) -> (u64, Option<VbanStallWarn>) {
        let mut s = lock(&self.stats);
        s.packets_sent += 1;
        s.send_errors += sent.errors;
        if sent.sent_100ns - sent.planned_100ns > VBAN_LATE_100NS {
            s.late_sends += 1;
        }
        if let Some(us) = sent.interval_us {
            if s.intervals_us.len() == VBAN_INTERVAL_WINDOW {
                s.intervals_us.pop_front();
            }
            s.intervals_us.push_back(us);
        }
        s.frame_counter = sent.counter;
        let stall = s
            .stalls
            .observe(sent.planned_100ns, sent.sent_100ns, sent.sent_label_100ns);
        (s.send_errors, stall)
    }

    /// Record what VBAN's clock still owes of a date step (100 ns, #224
    /// part 2), for `slew_owed_us`.
    fn record_slew(&self, owed_100ns: i64) {
        lock(&self.stats).slew_owed_us = owed_100ns / 10;
    }

    /// The telemetry for the API. #210 part 2 (review round 2): the
    /// counters are COPIED under the lock and everything else (the p99's
    /// sort, the ring, the targets) is computed after it: the real-time VBAN
    /// thread takes that lock on every packet, and a normal-priority API
    /// worker preempted while holding it would stall the thread.
    pub fn status(&self) -> VbanStatus {
        let cfg = self.config();
        let s = lock(&self.stats).clone();
        let (late_blocks, thin_margins, margin_us) = {
            let h = lock(&self.hand_offs);
            (h.late(), h.thin(), h.margin_us())
        };
        VbanStatus {
            enabled: cfg.enabled,
            running: self.is_running(),
            stream_name: cfg.stream_name.clone(),
            blocks_sent: s.blocks_sent,
            packets_sent: s.packets_sent,
            send_errors: s.send_errors,
            blocks_dropped: self.queue.dropped(),
            blocks_substituted: s.blocks_substituted,
            late_blocks,
            thin_margins,
            margin_us,
            gaps: s.gaps,
            late_sends: s.late_sends,
            late_max_us: s.stalls.late_max_us(),
            late_events: s.stalls.late_events(),
            send_interval_p99_us: percentile_ceil(&s.intervals_us, 99),
            frame_counter: s.frame_counter,
            slew_owed_us: s.slew_owed_us,
            targets: cfg
                .targets
                .iter()
                .map(|t| VbanTargetStatus {
                    target: t.spec.clone(),
                    addr: t.addr.map(|a| a.to_string()),
                    error: t.error.clone(),
                })
                .collect(),
        }
    }
}

/// One sent packet, for the counters and the stall log.
struct SentPacket {
    /// Its planned instant and when it went out (VBAN's timeline, 100 ns).
    planned_100ns: i64,
    sent_100ns: i64,
    /// The send reading's fleet label (UTC, #210 part 2).
    sent_label_100ns: i64,
    interval_us: Option<u64>,
    errors: u64,
    counter: u32,
}

/// The clock the VBAN thread paces on (the program's wall domain).
pub trait VbanClock {
    /// Now, 100 ns (the internal timeline, #224 part 2).
    fn now_100ns(&mut self) -> i64;
    /// Sleep `d_100ns`.
    fn sleep_100ns(&mut self, d_100ns: i64);
    /// What the clock still owes of a date step's remainder (100 ns, #224
    /// part 2; 0 for a clock that follows its wall).
    fn slew_owed_100ns(&self) -> i64;
    /// The summed movements of its wall's timeline at the fleet's date steps
    /// (100 ns, #224): a stamp that jumps by one is no hole (`vban_timing.rs`).
    fn moved_100ns(&self) -> i64 {
        0
    }
    /// The fleet label of this clock's reading `t_100ns` (`t + D(K_F)`,
    /// i.e. UTC), for the instant of a late packet (#210 part 2). A clock
    /// with no fleet shift (the tests') is its own label. VBAN's slewing
    /// clock reads `slew_owed` off its line, so for ~14 min after a date
    /// step the label is off UTC by that much: before it after a forward
    /// follow (≤ one slot), after it after a residue hold (≤ ~4 ms).
    fn label_100ns(&self, t_100ns: i64) -> i64 {
        t_100ns
    }
}

/// Where packets go (a UDP socket in production).
pub trait VbanSink {
    fn send_packet(&mut self, packet: &[u8], addr: SocketAddr) -> io::Result<usize>;
}

impl VbanSink for UdpSocket {
    fn send_packet(&mut self, packet: &[u8], addr: SocketAddr) -> io::Result<usize> {
        self.send_to(packet, addr)
    }
}

/// #233: the wait for a packet due at `at_100ns`, never negative, never more
/// than `max_100ns` ([`Timing::max_wait_100ns`]: a due time further ahead is
/// a clock mismatch; the thread never parks on it).
pub fn plan_wait_up_to(now_100ns: i64, at_100ns: i64, max_100ns: i64) -> i64 {
    (at_100ns - now_100ns).clamp(0, max_100ns)
}

/// Packet-to-packet interval in µs (0 on a backward clock read).
pub fn interval_us(prev_100ns: i64, now_100ns: i64) -> u64 {
    (now_100ns - prev_100ns).max(0) as u64 / 10
}

/// The sending side of one VBAN stream: its format and schedule, the rate
/// converter (#233), the fades and the stamps (#289 step 4), the encoder
/// (frame counter), the reusable packet buffer and the last send instant.
pub struct VbanSender {
    format: VbanFormat,
    timing: Timing,
    converter: VbanRateConverter,
    fades: Fades,
    stamps: Stamps,
    encoder: VbanEncoder,
    packets: Vec<u8>,
    last_send_100ns: Option<i64>,
}

impl VbanSender {
    /// #233: the sender of `out`'s destination.
    pub fn for_out(out: &VbanOut) -> Self {
        Self::with_converter(out, VbanRateConverter::new(out.format().rate_hz()))
    }

    /// #233 release review: the sender of `out`'s destination over
    /// `converter`. A converter dstack refused is the output's fault: it
    /// sends silence, and its status reads waiting with that reason.
    pub fn with_converter(out: &VbanOut, converter: VbanRateConverter) -> Self {
        let format = out.format();
        if let Some(why) = converter.failed() {
            out.set_fault(format!(
                "the {} Hz rate converter could not be built ({why}): the output sends silence",
                format.rate_hz()
            ));
            warn!(
                rate = format.rate_hz(),
                why,
                "vban output: the rate converter could not be built — the output sends silence"
            );
        }
        Self {
            format,
            timing: out.timing(),
            converter,
            fades: Fades::new(format.rate_hz()),
            stamps: Stamps::default(),
            encoder: VbanEncoder::default(),
            packets: empty_packets(format),
            last_send_100ns: None,
        }
    }

    /// The `nuFrame` the next packet carries.
    pub fn next_counter(&self) -> u32 {
        self.encoder.next_counter()
    }

    /// Send one block's packets (8 at 48 kHz INT24, #233: its destination's
    /// count) on their schedule to every resolved target, or nothing while
    /// the output is disabled or has no resolved target. #289 step 4: a block
    /// that does not follow the last one goes out under fades, and a missing
    /// boundary before it that is not due yet as silence. Returns the packets
    /// sent.
    pub fn send_block(
        &mut self,
        out: &VbanOut,
        block: &ProgramBlock,
        sink: &mut dyn VbanSink,
        clock: &mut dyn VbanClock,
    ) -> usize {
        if block.substituted {
            let n = out.record_substituted();
            if should_log(n) {
                warn!(
                    blocks_substituted = n,
                    due_100ns = crate::playback::fleet_shift::wire_100ns(block.due_100ns),
                    "vban output: a program pair's audio was not one program block — sent silence"
                );
            }
        }
        let cfg = out.config();
        if !cfg.is_active() {
            self.last_send_100ns = None; // a disabled gap is not a send interval
            if self.stamps.forget() {
                self.fades.forget();
            }
            return 0;
        }
        let due = block.due_100ns;
        let now = clock.now_100ns();
        let follow = self
            .stamps
            .see(due, now, clock.moved_100ns(), self.timing.delay_100ns);
        let mut sent = 0;
        if let Follow::Gap(missing) = follow {
            warn_gap(out.record_gap(), missing, due);
            for due in fills(self.timing, due, missing, now) {
                self.fades.change(self.converter.change_frames());
                sent += self.send_one(out, &cfg, due, None, sink, clock);
            }
        }
        if follow != Follow::Next {
            self.fades.change(self.converter.change_frames());
        }
        sent + self.send_one(out, &cfg, due, block.sound(), sink, clock)
    }

    /// The packets of the boundary `due_100ns` (`None` = silence).
    fn send_one(
        &mut self,
        out: &VbanOut,
        cfg: &VbanConfig,
        due_100ns: i64,
        samples: Option<&[f32]>,
        sink: &mut dyn VbanSink,
        clock: &mut dyn VbanClock,
    ) -> usize {
        self.encode(cfg, samples);
        let packets = self.format.packets_per_block();
        self.send_packets(out, cfg, due_100ns, packets, sink, clock);
        out.record_block();
        packets
    }

    /// One boundary (`None` = silence) into its packets, under the fades.
    fn encode(&mut self, cfg: &VbanConfig, samples: Option<&[f32]>) {
        let mixed = self.converter.change_frames();
        self.fades.coming(samples.is_none(), mixed);
        let samples = Some(self.fades.block(self.converter.convert(samples)));
        self.encoder
            .encode_into(self.format, &cfg.name_bytes, samples, &mut self.packets);
    }

    /// The first `count` packets [`Self::encode`] made, each on its schedule.
    fn send_packets(
        &mut self,
        out: &VbanOut,
        cfg: &VbanConfig,
        due_100ns: i64,
        count: usize,
        sink: &mut dyn VbanSink,
        clock: &mut dyn VbanClock,
    ) {
        let per_block = self.format.packets_per_block() as u32;
        let first = self.encoder.next_counter().wrapping_sub(per_block);
        let packets = self.packets.chunks_exact(self.format.packet_len());
        for (k, packet) in packets.take(count).enumerate() {
            let at = packet_send_at_in(self.format, due_100ns, self.timing.first_100ns, k);
            let now = clock.now_100ns();
            let wait = plan_wait_up_to(now, at, self.timing.max_wait_100ns);
            sleep_until(clock, now, now + wait);
            let sent_at = clock.now_100ns();
            let mut errors = 0;
            let mut last_error = None;
            for addr in cfg.targets.iter().filter_map(|t| t.addr) {
                if let Err(e) = sink.send_packet(packet, addr) {
                    errors += 1;
                    last_error = Some((addr, e));
                }
            }
            let (total_errors, stall) = out.record_packet(SentPacket {
                planned_100ns: at,
                sent_100ns: sent_at,
                sent_label_100ns: clock.label_100ns(sent_at),
                interval_us: self.last_send_100ns.map(|prev| interval_us(prev, sent_at)),
                errors,
                counter: first.wrapping_add(k as u32),
            });
            self.last_send_100ns = Some(sent_at);
            if let Some((addr, e)) = last_error
                && should_log(total_errors)
            {
                warn!(%e, %addr, send_errors = total_errors, "vban output: UDP send failed");
            }
            if let Some(stall) = stall {
                warn_late_packet(&stall, k, wait);
            }
        }
    }
}

/// #289 step 4: a hole's WARN, on the first and every 1000th.
#[cfg_attr(test, mutants::skip)] // logging only; the count is record_gap's (tested)
fn warn_gap(gaps: u64, missing: i64, due_100ns: i64) {
    if should_log(gaps) {
        warn!(
            gaps,
            missing,
            due_100ns = crate::playback::fleet_shift::wire_100ns(due_100ns),
            "vban output: program boundaries are missing (a fault) — faded out and in, silence in the ones not due yet"
        );
    }
}

/// #210 part 2: the WARN of a packet sent more than 10 ms after its planned
/// instant: when (UTC, to line up with a dev1 capture), how late, which
/// packet of its block, the wait before it and how many such packets the
/// rate limit skipped since the WARN before it. `waited_us` > 0: the thread
/// overslept that wait. 0: it came to the packet already late — a stall
/// before it (taking the block, or right after the packet before), a block
/// handed over late, or the packet before sent late. The decision is
/// `VbanStallLog::observe`'s (tested); logging only.
#[cfg_attr(test, mutants::skip)]
fn warn_late_packet(stall: &VbanStallWarn, packet: usize, wait_100ns: i64) {
    warn!(
        utc = %utc_label(stall.event.utc_ms * 10_000),
        late_us = stall.event.late_us,
        packet,
        waited_us = crate::playback::wallclock::to_us(wait_100ns),
        suppressed = stall.suppressed,
        "vban output: a packet went out more than 10 ms after its planned instant"
    );
}

/// The VBAN thread body: send every queued block on its schedule until the
/// output is stopped and drained, then its faded tail. Returns the sender (its frame counter).
/// `running` is held by a [`RunGuard`]: cleared at the end, and on a panic
/// the start error names the stop, so the outputs task rebuilds the output.
pub fn run_vban_loop(
    out: &VbanOut,
    sink: &mut dyn VbanSink,
    clock: &mut dyn VbanClock,
) -> VbanSender {
    let mut sender = VbanSender::for_out(out);
    let running = RunGuard::start(&out.running, &out.start_error, "VBAN");
    loop {
        let take = out.take_timeout(VBAN_IDLE_WAIT);
        // Read (= tick) the wall on every pass, also while nothing is sent
        // (disabled, no target, idle), so its anchor follows UTC like the
        // program wall and the first packets after enabling are on schedule.
        clock.now_100ns();
        out.record_slew(clock.slew_owed_100ns());
        match take {
            VbanTake::Block(block) => {
                sender.send_block(out, &block, sink, clock);
            }
            VbanTake::Idle => {}
            VbanTake::Stopped => break,
        }
    }
    sender.finish(out, sink, clock);
    drop(running);
    info!(
        packets_sent = out.status().packets_sent,
        next_counter = sender.next_counter(),
        "vban output: stopped"
    );
    sender
}

/// Windows: bind one UDP socket and run [`run_vban_loop`] on its own thread
/// (`vban-<id>`, [`vban_thread_name`], one per VBAN entry #233, `id` = the
/// entry's), paced on a [`WallVbanClock`]. #233 release review: everything
/// the thread logs is inside an `info_span!("vban_out", id, target)`, so
/// every line names its destination. #210 part 2: the thread is an MMCSS
/// "Pro Audio" thread at `AVRT_PRIORITY_HIGH` for its whole life
/// (`mmcss::join_pro_audio`; raised without MMCSS if it is refused or off).
#[cfg(windows)]
#[cfg_attr(test, mutants::skip)]
pub fn spawn_vban_thread(out: Arc<VbanOut>, id: String) {
    let watched = out.clone();
    let name = vban_thread_name(&id);
    let spawned = std::thread::Builder::new()
        .name(name.clone())
        .spawn(move || {
            // The target was resolved before the thread was started
            // (`audio_out_task::build`); its spec is the entry's host:port.
            let target = out
                .config()
                .targets
                .first()
                .map_or_else(String::new, |t| t.spec.clone());
            let _span = tracing::info_span!("vban_out", id = %id, target = %target).entered();
            // #233: bind first — a failed start is retried every 5 s, and must
            // not take a timer period or join MMCSS each time.
            let mut socket = match UdpSocket::bind(("0.0.0.0", 0)) {
                Ok(s) => s,
                Err(e) => {
                    tracing::error!(%e, "vban output: binding the UDP socket failed — no VBAN");
                    out.set_start_error(format!(
                        "the VBAN thread did not start: binding the UDP socket failed: {e}"
                    ));
                    return;
                }
            };
            crate::playback::pipeline_paced::request_high_res_timer();
            let _mmcss = crate::playback::mmcss::join_pro_audio(&name);
            let format = out.format();
            info!(
                id = %id,
                rate = format.rate_hz(),
                format = format.sample().as_str(),
                delay_100ns = out.timing().delay_100ns,
                first_100ns = out.timing().first_100ns,
                local = ?socket.local_addr().ok(),
                "vban output thread started"
            );
            // #224 part 2: SlewRemainder — a date step never bursts VBAN.
            let wall = crate::playback::wallclock::WallClock::system();
            let mut clock = WallVbanClock::slewing(wall);
            run_vban_loop(&out, &mut socket, &mut clock);
        });
    if let Err(e) = spawned {
        tracing::error!(%e, "vban output: spawning the thread failed");
        watched.set_start_error(format!(
            "the VBAN thread did not start: spawning it failed: {e}"
        ));
    }
}

#[path = "vban_timing.rs"]
mod timing;
pub use timing::Timing;
use timing::{Fades, Follow, Stamps, fills};

#[cfg(test)]
#[path = "vban_out_tests.rs"]
pub(crate) mod tests;
#[cfg(test)]
#[path = "vban_out_tests_dest.rs"]
mod tests_dest;
#[cfg(test)]
#[path = "vban_out_tests_instant.rs"]
mod tests_instant;
