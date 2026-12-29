//! #432: what used the CPU while SongPlayer was held up.
//!
//! SongPlayer's threads were held for about 0.2 s twice in a service at
//! Poprad (20.12.2026), and nothing on the PC said by what. A thread of its
//! own ([`run`]) keeps the last [`KEPT`] samples of Windows' process list and
//! core times, one a [`EVERY`]. A program boundary [`HELD_UP_US`] or more late,
//! or a stand that long of the sender's own thread ([`HoldUps`]), asks it ([`held_up`]) for the difference to the newest sample taken before
//! the boundary was due, and one line names it:
//!
//! - threads above ours took the CPUs: a process with much time, high `busy_pct`
//! - the hardware did: `worst_dpc_pct` / `worst_interrupt_pct`
//! - neither: the CPUs were idle, so our threads waited for each other (a lock)
//!
//! The two system calls are `process_load_win.rs`; everything here is pure.

use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::time::Duration;

use crate::playback::program_output_timing::BoundarySample;

/// A sample this often.
pub const EVERY: Duration = Duration::from_secs(1);
/// The samples kept: one of them is older than a hold-up of about 3 s.
pub const KEPT: usize = 4;
/// A boundary this late (µs) is a hold-up.
pub const HELD_UP_US: u64 = 100_000;
/// The processes the line names.
const NAMED: usize = 8;
/// 100 ns units in a ms.
const UNITS_PER_MS: i64 = 10_000;

/// How late a boundary was when it counts as a hold-up, µs.
pub fn held_up_us(sample: &BoundarySample) -> Option<u64> {
    let late = sample.ready_late_us.max(sample.vban_feed_late_us);
    (late >= HELD_UP_US).then_some(late)
}

/// At most one question per this much timeline (100 ns; 5 s), unless a longer
/// hold-up comes.
const ASK_EVERY_100NS: i64 = 50_000_000;

/// Which late boundaries are asked about. It sees every boundary, apart from
/// the late hand-off's WARN: that one looks at the sound's figure alone, and
/// a small lateness can use its limit up just before a hold-up.
#[derive(Debug, Default)]
pub struct HoldUps {
    /// The boundary and the lateness (µs) last asked about.
    last: Option<(i64, u64)>,
}

impl HoldUps {
    /// The boundary at `stamp_100ns`: how late (µs) when it is to be asked
    /// about. The boundaries a hold-up left waiting are no later than it.
    pub fn observe(&mut self, stamp_100ns: i64, sample: &BoundarySample) -> Option<u64> {
        self.admit(stamp_100ns, held_up_us(sample)?)
    }

    /// The sender's thread stood for `took` in one pass of its loop: the
    /// boundaries it would have made late are dropped, so none tells of it.
    pub fn stood(&mut self, at_100ns: i64, took: Duration) -> Option<u64> {
        let took = u64::try_from(took.as_micros()).unwrap_or(u64::MAX);
        (took >= HELD_UP_US).then_some(())?;
        self.admit(at_100ns, took)
    }

    /// One limit for both.
    fn admit(&mut self, stamp_100ns: i64, late: u64) -> Option<u64> {
        if let Some((at, told)) = self.last
            && stamp_100ns < at + ASK_EVERY_100NS
            && late <= told
        {
            return None;
        }
        self.last = Some((stamp_100ns, late));
        Some(late)
    }
}

/// One process's CPU time since its start, 100 ns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: u64,
    /// When it started: a pid is used again.
    pub created: i64,
    pub name: String,
    pub user: i64,
    pub kernel: i64,
}

/// One core's times since the PC's start, 100 ns. `kernel` holds `idle`,
/// `dpc` and `interrupt`, as Windows counts them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Core {
    pub idle: i64,
    pub kernel: i64,
    pub user: i64,
    pub dpc: i64,
    pub interrupt: i64,
}

/// What Windows answered at `at` (a monotonic clock, read after the answer).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    pub at: Duration,
    /// How long the reading took.
    pub took: Duration,
    pub processes: Vec<Process>,
    pub cores: Vec<Core>,
}

fn bytes<const N: usize>(buf: &[u8], at: usize) -> Option<[u8; N]> {
    buf.get(at..at.checked_add(N)?)?.try_into().ok()
}
fn long(buf: &[u8], at: usize) -> Option<i64> {
    bytes(buf, at).map(i64::from_le_bytes)
}

/// The entries of `SystemProcessInformation` (64-bit Windows) in `buf`, which
/// Windows filled at the address `base` (a name is a pointer into it). The
/// idle process (pid 0) is left out: its time is the cores' `idle`.
pub fn parse_processes(buf: &[u8], base: u64) -> Vec<Process> {
    let mut found = Vec::new();
    let mut entry = 0usize;
    while let Some(process) = parse_process(buf, base, entry) {
        if process.pid != 0 {
            found.push(process);
        }
        let next = bytes(buf, entry).map_or(0, u32::from_le_bytes);
        if next == 0 {
            break;
        }
        entry += next as usize;
    }
    found
}

/// `SYSTEM_PROCESS_INFORMATION` at `entry`: CreateTime 32, UserTime 40,
/// KernelTime 48, ImageName 56 (length in bytes, then the pointer at 64),
/// UniqueProcessId 80.
fn parse_process(buf: &[u8], base: u64, entry: usize) -> Option<Process> {
    let pid = bytes(buf, entry + 80).map(u64::from_le_bytes)?;
    let len = usize::from(bytes(buf, entry + 56).map(u16::from_le_bytes)?);
    let name = bytes(buf, entry + 64)
        .map(u64::from_le_bytes)
        .and_then(|address| usize::try_from(address.checked_sub(base)?).ok())
        .and_then(|at| buf.get(at..at.checked_add(len)?))
        .map(|name| {
            let units = name
                .as_chunks::<2>()
                .0
                .iter()
                .map(|u| u16::from_le_bytes(*u));
            String::from_utf16_lossy(&units.collect::<Vec<_>>())
        })
        .unwrap_or_default();
    Some(Process {
        pid,
        created: long(buf, entry + 32)?,
        name,
        user: long(buf, entry + 40)?,
        kernel: long(buf, entry + 48)?,
    })
}

/// One core in `SystemProcessorPerformanceInformation`, bytes.
pub const CORE_BYTES: usize = 48;

/// The entries of `SystemProcessorPerformanceInformation`.
pub fn parse_cores(buf: &[u8]) -> Vec<Core> {
    let core = |b: &[u8]| {
        Some(Core {
            idle: long(b, 0)?,
            kernel: long(b, 8)?,
            user: long(b, 16)?,
            dpc: long(b, 24)?,
            interrupt: long(b, 32)?,
        })
    };
    buf.as_chunks::<CORE_BYTES>()
        .0
        .iter()
        .filter_map(|b| core(b))
        .collect()
}

/// The newest of `samples` (oldest first) taken before a boundary that is
/// `late` at `now` was due.
pub fn before_hold_up(samples: &[Sample], now: Duration, late: Duration) -> Option<&Sample> {
    samples.iter().rev().find(|s| s.at + late <= now)
}

/// The CPU time one process used between two samples, ms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Used {
    pub name: String,
    pub pid: u64,
    pub user_ms: i64,
    pub kernel_ms: i64,
}

/// What used the CPU between two samples.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Load {
    pub span_ms: u64,
    /// Of all cores together.
    pub busy_pct: f64,
    /// Of the core with the most.
    pub worst_dpc_pct: f64,
    pub worst_interrupt_pct: f64,
    /// The processes that used at least 1 ms, the most first.
    pub used: Vec<Used>,
    /// Busy time no process of the reading used: of those that ended before
    /// it, and the cores' DPCs and interrupts.
    pub unnamed_ms: i64,
    /// The processes of the sample before that are gone.
    pub ended: Vec<String>,
}

impl Load {
    pub fn between(before: &Sample, after: &Sample) -> Self {
        let cores = || before.cores.iter().zip(&after.cores);
        let total = |b: &Core, a: &Core| (a.kernel - b.kernel) + (a.user - b.user);
        let all: i64 = cores().map(|(b, a)| total(b, a)).sum();
        let idle: i64 = cores().map(|(b, a)| a.idle - b.idle).sum();
        let worst = |of: fn(&Core) -> i64| {
            cores()
                .map(|(b, a)| pct(of(a) - of(b), total(b, a)))
                .fold(0.0, f64::max)
        };
        let same = |a: &Process, b: &Process| a.pid == b.pid && a.created == b.created;
        let mut of_processes = 0;
        let mut used: Vec<Used> = after
            .processes
            .iter()
            .map(|now| {
                let was = before.processes.iter().find(|p| same(p, now));
                let (user, kernel) = was.map_or((0, 0), |p| (p.user, p.kernel));
                of_processes += (now.user - user) + (now.kernel - kernel);
                Used {
                    name: now.name.clone(),
                    pid: now.pid,
                    user_ms: (now.user - user) / UNITS_PER_MS,
                    kernel_ms: (now.kernel - kernel) / UNITS_PER_MS,
                }
            })
            .filter(|u| u.user_ms + u.kernel_ms > 0)
            .collect();
        used.sort_by_key(|u| std::cmp::Reverse(u.user_ms + u.kernel_ms));
        Self {
            span_ms: u64::try_from(after.at.saturating_sub(before.at).as_millis())
                .unwrap_or(u64::MAX),
            busy_pct: pct(all - idle, all),
            worst_dpc_pct: worst(|c| c.dpc),
            worst_interrupt_pct: worst(|c| c.interrupt),
            used,
            unnamed_ms: ((all - idle - of_processes) / UNITS_PER_MS).max(0),
            ended: before
                .processes
                .iter()
                .filter(|was| !after.processes.iter().any(|now| same(was, now)))
                .map(|was| was.name.clone())
                .collect(),
        }
    }

    /// The processes for the line: `Arena.exe(12) 310+45 ms, …` (user+kernel).
    pub fn named(&self) -> String {
        let one = |u: &Used| format!("{}({}) {}+{} ms", u.name, u.pid, u.user_ms, u.kernel_ms);
        let named: Vec<String> = self.used.iter().take(NAMED).map(one).collect();
        named.join(", ")
    }
}

/// `part` of `all` in %, one decimal; 0 of nothing.
fn pct(part: i64, all: i64) -> f64 {
    if all <= 0 {
        return 0.0;
    }
    (part as f64 * 1000.0 / all as f64).round() / 10.0
}

/// The answer to one hold-up: how late (µs), the reading taken for it and the
/// load since the sample before it (`None`: none is old enough).
pub struct Answer {
    pub late_us: u64,
    pub took: Duration,
    pub load: Option<Load>,
}

/// The sampler's loop until its last asker is gone: `read` a sample every
/// [`EVERY`] and one for each hold-up, whose answer goes to `tell`.
pub fn run(
    asked: &Receiver<u64>,
    every: Duration,
    mut read: impl FnMut() -> Option<Sample>,
    mut tell: impl FnMut(Answer),
) {
    let mut kept: Vec<Sample> = Vec::with_capacity(KEPT + 1);
    loop {
        let late_us = match asked.recv_timeout(every) {
            Ok(late_us) => Some(late_us),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let Some(sample) = read() else { continue };
        if let Some(late_us) = late_us {
            let late = Duration::from_micros(late_us);
            tell(Answer {
                late_us,
                took: sample.took,
                load: before_hold_up(&kept, sample.at, late).map(|b| Load::between(b, &sample)),
            });
        }
        kept.push(sample);
        if kept.len() > KEPT {
            kept.remove(0);
        }
    }
}

/// The running sampler's queue; empty off Windows and until it started.
static ASK: OnceLock<SyncSender<u64>> = OnceLock::new();

/// The program's sender was held up ([`HoldUps::observe`]): asks for the
/// CPU's use. Never waits.
#[cfg_attr(test, mutants::skip)]
pub fn held_up(late_us: u64) {
    let Some(ask) = ASK.get() else {
        return;
    };
    match ask.try_send(late_us) {
        Ok(()) | Err(TrySendError::Full(_)) => {}
        Err(TrySendError::Disconnected(_)) => {
            tracing::warn!(late_us, "held up: the CPU sampler is gone");
        }
    }
}

/// Starts the sampler (Windows; nothing elsewhere).
#[cfg_attr(test, mutants::skip)]
pub fn start() {
    #[cfg(windows)]
    {
        let (ask, asked) = std::sync::mpsc::sync_channel(1);
        if ASK.set(ask).is_ok() {
            super::process_load_win::spawn(asked);
        }
    }
}

/// The line of one hold-up.
#[cfg_attr(test, mutants::skip)]
pub fn warn_held_up(answer: &Answer) {
    let read_us = u64::try_from(answer.took.as_micros()).unwrap_or(u64::MAX);
    let Some(load) = &answer.load else {
        tracing::warn!(
            late_us = answer.late_us,
            read_us,
            "held up: no CPU sample from before it"
        );
        return;
    };
    tracing::warn!(
        late_us = answer.late_us,
        span_ms = load.span_ms,
        busy_pct = load.busy_pct,
        worst_dpc_pct = load.worst_dpc_pct,
        worst_interrupt_pct = load.worst_interrupt_pct,
        read_us,
        unnamed_ms = load.unnamed_ms,
        ended = %load.ended.join(", "),
        processes = %load.named(),
        "held up: the CPU's use since the sample before the late boundary (per process user+kernel)"
    );
}

#[cfg(test)]
#[path = "process_load_tests.rs"]
mod tests;
