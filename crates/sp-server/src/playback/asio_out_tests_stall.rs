//! #289 step 3 (design 6814927800, the owner's ruling 6860359169): what an
//! ASIO / Dante output does when the hand-off stops. The program hands each
//! block a slot ahead of its boundary; a block that has not come when the
//! ring is about to run dry is ONE silence under fades, counted as a late
//! block, never a run of unfaded underruns. What comes late plays whole and
//! the ratio drains the lag: nothing is skipped. The real worker, servo,
//! resampler and splice run here, over a scripted card that calls back on
//! its own time and a loop that wakes when the worker asked.

use super::fake::{FakeDevice, dvs};
use super::*;
use crate::playback::audio_out_block::ProgramBlock;
use sp_core::audio_outputs::{AsioDest, OutputEntry};

const T0: i64 = 17_900_000_000_000_000;
const SLOT: i64 = 333_333;
const MS: i64 = 10_000;
/// The program's constant sample.
const LEVEL: f32 = 0.25;
/// A 5 ms fade of [`LEVEL`] at 96 kHz moves this much a sample; the splice's
/// one silent frame and the resampler's ripple stay under twice that.
const FADE_STEP: f32 = LEVEL / 480.0;

fn out(delay_ms: u32) -> AsioOut {
    let mut entry = OutputEntry::asio(
        "out-3",
        "DVS",
        AsioDest {
            driver: "Dante Virtual Soundcard (x64)".into(),
            channels: [0, 1],
            loop_check: false,
        },
    );
    entry.delay_ms = delay_ms;
    AsioOut::for_entry(&entry).unwrap()
}

fn block(k: i64) -> ProgramBlock {
    ProgramBlock {
        due_100ns: T0 + k * SLOT,
        samples: Some(vec![LEVEL; 3200].into()),
        substituted: false,
    }
}

/// The worker's loop over a 128-frame / 96 kHz card.
struct Rig {
    out: AsioOut,
    card: FakeDevice,
    worker: AsioWorker,
    callbacks: i64,
    /// When the loop wakes with no block.
    wake: i64,
}

impl Rig {
    fn new(delay_ms: u32) -> Self {
        let out = out(delay_ms);
        let mut card = FakeDevice::answering(vec![Ok(dvs(96_000.0))]);
        let mut worker = AsioWorker::new(T0);
        let wait = worker.step(&out, &mut card, T0, None);
        Self {
            out,
            card,
            worker,
            callbacks: 0,
            wake: T0 + wait,
        }
    }

    fn step(&mut self, at: i64, block: Option<ProgramBlock>) {
        // The card's callbacks due by then (128 frames: 1.3333 ms).
        let due = (at - T0) * 3 / 40_000;
        self.card.drain((due - self.callbacks) as u32);
        self.callbacks = due;
        self.wake = at
            + self
                .worker
                .step(&self.out, &mut self.card, at, block)
                .max(1);
    }

    /// Block `k` comes at `at` (the loop's own wakes before it run first,
    /// each up to 1 ms late like a real timer).
    fn hand(&mut self, at: i64, k: i64) {
        while self.wake + MS < at {
            self.step(self.wake + MS, None);
        }
        self.step(at, Some(block(k)));
    }

    /// Blocks `from..to`, each a slot ahead of its stamp and 0.5 ms late.
    fn steady(&mut self, from: i64, to: i64) {
        for k in from..to {
            self.hand(ahead(k), k);
        }
    }

    /// The silences the card played after the start, frames each.
    fn silences(&self) -> Vec<usize> {
        let left: Vec<f32> = self.card.played.iter().step_by(2).copied().collect();
        let first = left.iter().position(|&x| x > LEVEL * 0.9).expect("audio");
        left[first..]
            .chunk_by(|a, b| (*a == 0.0) == (*b == 0.0))
            .filter(|run| run[0] == 0.0)
            .map(<[f32]>::len)
            .collect()
    }

    /// The largest step between two samples the card played.
    fn worst_step(&self) -> f32 {
        let left: Vec<f32> = self.card.played.iter().step_by(2).copied().collect();
        left.windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max)
    }

    /// The status as the API serves it.
    fn json(&self) -> serde_json::Value {
        serde_json::to_value(self.out.snapshot().status).unwrap()
    }
}

/// When block `k` is handed over in steady state.
fn ahead(k: i64) -> i64 {
    T0 + (k - 1) * SLOT + 5_000
}

/// The stall resolume-snv measured (6613515412: 330.6 ms): blocks 60..70
/// come together. The card plays one silence under fades, no callback is
/// short, every late block plays whole (no skip, no overflow), and the lag
/// is left to the ratio.
#[test]
fn a_330_ms_stall_is_one_faded_silence_and_nothing_is_skipped() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    let back = ahead(60) + 330 * MS;
    for k in 60..70 {
        r.hand(back, k);
    }
    r.steady(70, 100);
    let s = r.out.snapshot().status;
    assert_eq!(r.card.underruns, 0, "{s:?}");
    assert_eq!((s.hard_recentres, s.overflows), (0, 0), "{s:?}");
    assert_eq!(r.out.snapshot().blocks_sent, 99);
    let silences = r.silences();
    assert_eq!(silences.len(), 1, "one silence: {silences:?}");
    // The stall less what the ring held: 330 − 100 ms, and the few ms the
    // worker keeps in front of the card.
    let ms = silences[0] as f64 / 96.0;
    assert!((230.0..250.0).contains(&ms), "{ms} ms of silence");
    assert!(r.worst_step() < 2.0 * FADE_STEP, "{}", r.worst_step());
    // Late by about that much, and the ratio works on it.
    assert!((225.0..250.0).contains(&s.offset_ms), "{s:?}");
    assert!(s.ppm < 0.0, "fewer frames: {s:?}");
}

/// One event for the ledger: one late block, no underrun.
#[test]
fn a_stall_counts_one_late_block() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    assert_eq!(r.json()["late_blocks"], 0);
    for k in 60..70 {
        r.hand(ahead(60) + 330 * MS, k);
    }
    r.steady(70, 100);
    assert_eq!(r.json()["late_blocks"], 1);
}

/// A block a little past the ring's end costs a little silence, not a
/// whole slot of it, and leaves the output that little late.
#[test]
fn a_block_just_past_the_rings_end_costs_only_its_own_lateness() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    // The ring holds about 95 ms in front of the card (100 less the
    // splice's hold): 5 ms past it.
    r.hand(ahead(60) + 100 * MS, 60);
    r.hand(ahead(60) + 100 * MS, 61);
    r.hand(ahead(60) + 100 * MS, 62);
    r.steady(63, 100);
    let s = r.out.snapshot().status;
    assert_eq!((r.card.underruns, s.hard_recentres), (0, 0), "{s:?}");
    assert_eq!(r.silences().len(), 1);
    assert!(r.silences()[0] < 1_500, "{:?} frames", r.silences());
    assert!(r.worst_step() < 2.0 * FADE_STEP, "{}", r.worst_step());
    assert!((0.0..15.0).contains(&s.offset_ms), "{s:?}");
}

/// The worker's own thread stands still for 225 ms (no silence can be made
/// in time: the callbacks run short), then finds the late blocks queued. The
/// lag of almost four slots and the block handed a slot ahead both fit in the
/// ring: nothing overflows, with a delay or without.
#[test]
fn a_worker_stall_of_almost_four_slots_does_not_overflow_the_ring() {
    for delay_ms in [0, 300] {
        let mut r = Rig::new(delay_ms);
        r.steady(1, 60);
        let back = ahead(60) + (225 + i64::from(delay_ms)) * MS;
        r.wake = back;
        let late = 60 + (225 + i64::from(delay_ms)) * MS / SLOT;
        for k in 60..=late {
            r.hand(back, k);
        }
        r.steady(late + 1, late + 40);
        let s = r.out.snapshot().status;
        assert!(r.card.underruns > 0, "the card ran dry: {s:?}");
        assert_eq!((s.overflows, s.hard_recentres), (0, 0), "{s:?}");
        assert!((120.0..133.0).contains(&s.offset_ms), "{s:?}");
    }
}
