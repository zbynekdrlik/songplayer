//! #432: the two Windows calls behind [`process_load`](super::process_load)
//! and the sampler's thread. No process is opened and none is started.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS, SystemProcessInformation,
    SystemProcessorPerformanceInformation,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};

use super::process_load::{self, Sample};

/// `STATUS_INFO_LENGTH_MISMATCH`: the answer is longer than the buffer.
const TOO_SHORT: i32 = 0xC000_0004_u32 as i32;

/// The answer to `class` in `buf` (u64s: the entries are 8-byte aligned), its
/// length in bytes. The buffer grows until the answer fits and is kept.
/// Windows refuses the cores' times as too short in a buffer that is not a
/// whole number of entries, however large: the room is cut to `unit` bytes.
fn query(
    class: SYSTEM_INFORMATION_CLASS,
    unit: usize,
    buf: &mut Vec<u64>,
) -> Result<usize, String> {
    for _ in 0..8 {
        let room = u32::try_from(buf.len() * 8 / unit * unit).unwrap_or(0);
        let mut len = 0u32;
        // SAFETY: the buffer is `room` bytes and writable for the call.
        let status =
            unsafe { NtQuerySystemInformation(class, buf.as_mut_ptr().cast(), room, &mut len) };
        match status {
            0.. => return Ok((len as usize).min(buf.len() * 8)),
            // Processes start between two calls: some room to spare.
            TOO_SHORT => buf.resize((len as usize + 65_536) / 8, 0),
            other => return Err(format!("NtQuerySystemInformation({class}): {other:#010x}")),
        }
    }
    Err(format!(
        "NtQuerySystemInformation({class}): the answer keeps growing"
    ))
}

fn filled(buf: &[u64], len: usize) -> &[u8] {
    // SAFETY: `len` is at most the buffer's bytes (`query`); any byte is a u8.
    unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), len.min(buf.len() * 8)) }
}

/// Reads one sample; `start` is the clock's zero.
pub(super) fn read(start: Instant, buf: &mut Vec<u64>) -> Result<Sample, String> {
    let began = start.elapsed();
    let len = query(SystemProcessInformation, 8, buf)?;
    let processes = process_load::parse_processes(filled(buf, len), buf.as_ptr() as u64);
    let len = query(
        SystemProcessorPerformanceInformation,
        process_load::CORE_BYTES,
        buf,
    )?;
    let cores = process_load::parse_cores(filled(buf, len));
    let at = start.elapsed();
    Ok(Sample {
        at,
        took: at.saturating_sub(began),
        processes,
        cores,
    })
}

/// The sampler's thread, below the paced ones: it never takes a core from
/// them. After a failed reading it goes on, and says so once.
pub(super) fn spawn(asked: Receiver<u64>) {
    let spawned = std::thread::Builder::new()
        .name("process-load".into())
        .spawn(move || {
            // SAFETY: the pseudo handle of this thread.
            if unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) } == 0 {
                tracing::warn!("held up: the CPU sampler keeps the normal priority");
            }
            let start = Instant::now();
            let mut buf = Vec::new();
            let mut failed = false;
            let mut costs = Costs::default();
            process_load::run(
                &asked,
                process_load::EVERY,
                || match read(start, &mut buf) {
                    Ok(sample) => {
                        costs.add(sample.took);
                        Some(sample)
                    }
                    Err(e) => {
                        if !std::mem::replace(&mut failed, true) {
                            tracing::warn!("held up: no CPU sample: {e}");
                        }
                        None
                    }
                },
                |answer| process_load::warn_held_up(&answer),
            );
        });
    if let Err(e) = spawned {
        tracing::warn!("held up: the CPU sampler did not start: {e}");
    }
}

/// The readings' own cost, one line an hour.
#[derive(Default)]
struct Costs {
    readings: u32,
    sum: Duration,
    worst: Duration,
}

impl Costs {
    fn add(&mut self, took: Duration) {
        self.readings += 1;
        self.sum += took;
        self.worst = self.worst.max(took);
        // The first line after a minute, so a deploy can be checked by it.
        if self.readings == 60 || self.readings == 3_600 {
            tracing::info!(
                readings = self.readings,
                mean_us = (self.sum / self.readings).as_micros() as u64,
                worst_us = self.worst.as_micros() as u64,
                "held up: the CPU sampler's own cost"
            );
        }
        if self.readings == 3_600 {
            *self = Self::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::process_load::Load;

    /// The offsets hold on this Windows: this process is found by its id and
    /// its name, and the time it burns is its own.
    #[test]
    fn this_process_is_found_with_the_time_it_uses() {
        let start = Instant::now();
        let mut buf = Vec::new();
        let before = read(start, &mut buf).unwrap();
        let burn = Instant::now();
        while burn.elapsed() < Duration::from_millis(400) {
            std::hint::spin_loop();
        }
        let after = read(start, &mut buf).unwrap();
        let load = Load::between(&before, &after);
        let me = u64::from(std::process::id());
        let mine = load
            .used
            .iter()
            .find(|u| u.pid == me)
            .expect("this process");
        let exe = std::env::current_exe().unwrap();
        assert_eq!(mine.name, exe.file_name().unwrap().to_string_lossy());
        assert!(mine.user_ms + mine.kernel_ms >= 100, "{mine:?}");
        assert!(!after.cores.is_empty());
        assert!(load.busy_pct > 0.0 && load.busy_pct <= 100.0, "{load:?}");
    }
}
