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
    entry.delay_ms = f64::from(delay_ms);
    AsioOut::for_entry(&fake::from_before(entry)).unwrap()
}

fn block(k: i64, level: f32) -> ProgramBlock {
    ProgramBlock {
        due_100ns: T0 + k * SLOT,
        samples: Some(vec![level; 3200].into()),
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
    /// From this block on the program holds −[`LEVEL`]: what a hole hides
    /// must show, a constant would sound the same across it.
    flip: i64,
    /// How far the program's wall stepped (the card's time did not).
    stepped: i64,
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
            flip: i64::MAX,
            stepped: 0,
        }
    }

    fn step(&mut self, at: i64, block: Option<ProgramBlock>) {
        // The card's callbacks due by then (128 frames: 1.3333 ms).
        let due = (at - self.stepped - T0) * 3 / 40_000;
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
        let level = if k < self.flip { LEVEL } else { -LEVEL };
        self.step(at, Some(block(k, level)));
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

    /// The largest step between two samples the card played, the start too.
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
    r.steady(70, 140);
    let s = r.out.snapshot().status;
    assert_eq!(r.card.underruns, 0, "{s:?}");
    assert_eq!((s.hard_recentres, s.overflows), (0, 0), "{s:?}");
    assert_eq!(r.out.snapshot().blocks_sent, 139);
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

/// A boundary that never comes, the ring far from dry: its slot of silence
/// stands in its own place, under fades, and the blocks after it are on
/// time. No late block: the hand-off never stopped for long.
#[test]
fn a_boundary_that_never_comes_is_its_own_slot_of_silence() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    r.steady(61, 130);
    let s = r.out.snapshot().status;
    assert_eq!(
        (r.card.underruns, s.hard_recentres, s.late_blocks),
        (0, 1, 0)
    );
    assert_eq!(r.silences().len(), 1);
    let ms = r.silences()[0] as f64 / 96.0;
    // The slot, + the resampler's window (5.3 ms) over the change: its
    // output there is the old program's end, muted.
    assert!((37.5..40.0).contains(&ms), "{ms} ms of silence");
    assert!(r.worst_step() < 2.0 * FADE_STEP, "{}", r.worst_step());
    assert!(s.offset_ms.abs() < 1.0, "{s:?}");
}

/// The program moved on across the hole (the content after it is not the
/// content before): the change lies in the silence, never in the fade in.
#[test]
fn a_boundary_that_never_comes_hides_the_change_of_the_program() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    r.flip = 61;
    r.steady(61, 130);
    let s = r.out.snapshot().status;
    assert_eq!((r.card.underruns, s.hard_recentres), (0, 1));
    assert_eq!(r.silences().len(), 1);
    assert!(r.worst_step() < 2.0 * FADE_STEP, "{}", r.worst_step());
}

/// The same after a late block's silence.
#[test]
fn blocks_missing_in_a_silence_hide_the_change_of_the_program() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    r.flip = 63;
    r.steady(63, 130);
    let s = r.out.snapshot().status;
    assert_eq!((r.card.underruns, s.late_blocks), (0, 1));
    assert!(r.worst_step() < 2.0 * FADE_STEP, "{}", r.worst_step());
}

/// An output that opens in the middle of a song starts on a fade.
#[test]
fn the_first_block_starts_on_a_fade() {
    let mut r = Rig::new(0);
    r.steady(1, 20);
    assert!(r.worst_step() < 2.0 * FADE_STEP, "{}", r.worst_step());
}

/// The hard re-centres and the last one's cause, as the API serves them.
fn hard(r: &Rig) -> (u64, serde_json::Value) {
    let s = r.json();
    let n = s["hard_recentres"].as_u64().unwrap();
    (n, s["last_hard_recentre"]["cause"].clone())
}

/// A boundary that never comes while the output still lags after a stall:
/// the ring holds far over the floor, so nothing is inserted (the hole
/// shortens the lag), but the program changes: a fade out and in, counted.
#[test]
fn a_boundary_missing_while_the_output_lags_is_faded_and_counted() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    for k in 60..70 {
        r.hand(ahead(60) + 330 * MS, k);
    }
    // Past the windows the stall spoils.
    r.steady(70, 180);
    let before = r.out.snapshot().status.latency_ms;
    r.flip = 181;
    r.steady(181, 260);
    let s = r.out.snapshot().status;
    assert!(r.worst_step() < 2.0 * FADE_STEP, "{}", r.worst_step());
    assert_eq!(hard(&r), (1, "missing".into()));
    assert_eq!((r.card.underruns, s.late_blocks), (0, 1), "{s:?}");
    let silences = r.silences();
    assert_eq!(silences.len(), 2, "{silences:?}");
    assert!(silences[1] < 600, "the change's window only: {silences:?}");
    let shorter = before - s.latency_ms;
    assert!((30.0..36.0).contains(&shorter), "{shorter} {s:?}");
}

/// The same hole made by a queue that drops a block of the burst, and on an
/// output whose delay keeps it over the floor.
#[test]
fn a_block_dropped_in_a_burst_or_on_a_delayed_output_is_faded_and_counted() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    r.flip = 66;
    for k in (60..70).filter(|k| *k != 65) {
        r.hand(ahead(60) + 330 * MS, k);
    }
    r.steady(70, 100);
    assert!(r.worst_step() < 2.0 * FADE_STEP, "{}", r.worst_step());
    assert_eq!(hard(&r), (1, "missing".into()));

    let mut r = Rig::new(300);
    r.steady(1, 60);
    r.flip = 61;
    r.steady(61, 100);
    assert!(r.worst_step() < 2.0 * FADE_STEP, "{}", r.worst_step());
    assert_eq!(hard(&r), (1, "missing".into()));
}

/// A hole right behind the first block: the latency the priming set is the
/// one the next block is held against.
#[test]
fn a_boundary_missing_right_after_the_priming_is_counted() {
    let mut r = Rig::new(300);
    r.steady(1, 2);
    r.steady(3, 40);
    assert_eq!(hard(&r), (1, "missing".into()));
}

/// The two decisions at their edges: half a slot either way (the grid's
/// slots are 333 333 or 333 334).
#[test]
fn a_jump_and_a_hole_begin_past_half_a_slot() {
    let fed = |due_100ns, latency_100ns| feed::Fed {
        due_100ns,
        latency_100ns,
        silent: false,
    };
    let half = SLOT / 2;
    let follows = |gap| feed::follows(fed(T0, 0), fed(T0 + gap, 0));
    for (gap, yes) in [
        (SLOT, true),
        (SLOT + 1, true),
        (SLOT + half - 1, true),
        (SLOT + half, false),
        (SLOT - half + 1, true),
        (SLOT - half, false),
        (2 * SLOT, false),
        (0, false),
        (-SLOT, false),
    ] {
        assert_eq!(follows(gap), yes, "{gap}");
    }
    let shorter = |by| feed::shorter(fed(T0, 700_000), fed(T0, 700_000 - by));
    assert!(shorter(half + 1) && shorter(SLOT));
    assert!(!shorter(half) && !shorter(0) && !shorter(-SLOT));
}

/// The program's wall steps: the stamps and the hand-offs jump together,
/// the ring keeps what it held. No audio is missing: no fault, and the
/// jump of the program is still under fades.
#[test]
fn a_step_of_the_wall_is_no_missing_boundary() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    r.stepped = 5 * SLOT;
    r.wake += r.stepped;
    r.flip = 65;
    r.steady(65, 130);
    assert!(r.worst_step() < 2.0 * FADE_STEP, "{}", r.worst_step());
    assert_eq!(hard(&r), (0, serde_json::Value::Null));
    assert_eq!(r.card.underruns, 0);
}

/// The blocks that come one by one are never a hole: no fade, no silence.
#[test]
fn a_program_without_a_hole_is_never_faded() {
    let mut r = Rig::new(0);
    r.steady(1, 200);
    assert_eq!(r.silences(), Vec::<usize>::new());
    assert_eq!(hard(&r), (0, serde_json::Value::Null));
}

/// Three boundaries that never come: the ring runs down, one silence, and
/// the next block waits in it for its own instant (no lag, no hard
/// re-centre).
#[test]
fn a_block_after_missing_ones_waits_for_its_instant_in_the_silence() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    r.steady(63, 130);
    let s = r.out.snapshot().status;
    assert_eq!(
        (r.card.underruns, s.hard_recentres, s.late_blocks),
        (0, 0, 1)
    );
    assert_eq!(r.silences().len(), 1);
    let ms = r.silences()[0] as f64 / 96.0;
    // Three slots and the resampler's window (5.3 ms) over the change.
    assert!((103.5..107.5).contains(&ms), "{ms} ms of silence");
    assert!(r.worst_step() < 2.0 * FADE_STEP, "{}", r.worst_step());
    assert!(s.offset_ms.abs() < 1.0, "{s:?}");
}

/// How early the blocks come: about a slot + the target in steady state; a
/// block that comes 2–5 ms before the ring would fail is a thin margin, one
/// after it a late block with a negative margin.
#[test]
fn the_margins_name_a_thin_and_a_late_block() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    let s = r.out.snapshot().status;
    let m = s.margin_us.expect("measured");
    // 100 ms − 5 ms of hold − one 1.3 ms callback, ± a callback.
    assert!((91_000..95_500).contains(&m.p50), "{m:?}");
    assert_eq!((s.thin_margins, s.late_blocks), (0, 0));
    // About 4 ms before the ring would fail.
    for k in 60..63 {
        r.hand(ahead(60) + 89 * MS, k);
    }
    r.steady(63, 100);
    let s = r.out.snapshot().status;
    assert_eq!((s.thin_margins, s.late_blocks), (1, 0), "{s:?}");
    assert_eq!(r.silences().len(), 0);
    for k in 100..104 {
        r.hand(ahead(100) + 120 * MS, k);
    }
    r.steady(104, 140);
    let s = r.out.snapshot().status;
    assert_eq!((s.thin_margins, s.late_blocks), (1, 1), "{s:?}");
    let min = s.margin_us.unwrap().min;
    assert!((-32_000..-20_000).contains(&min), "{min}");
}

/// An output that waits for its first block plays nothing and counts
/// nothing: silence belongs to a block that is late.
#[test]
fn an_output_with_no_block_yet_makes_no_silence() {
    let mut r = Rig::new(0);
    while r.wake < T0 + 1_000 * MS {
        r.step(r.wake, None);
    }
    let s = r.out.snapshot().status;
    assert_eq!((r.card.ring_frames(), s.late_blocks), (0, 0), "{s:?}");
}

/// The worker asks to be woken no later than the ring's low mark: a poll
/// while the ring is far over it, the time left near it, half a ms at least
/// (never a spin).
#[test]
fn the_worker_waits_a_poll_or_until_the_rings_low_mark() {
    let mut r = Rig::new(0);
    r.steady(1, 60);
    let wait = |r: &mut Rig, at: i64| r.worker.step(&r.out, &mut r.card, at, None);
    let at = ahead(60);
    assert_eq!(wait(&mut r, at), POLL_100NS);
    // Down to 400 frames: 80 over the mark of 128 + 192, 0.8333 ms.
    let over = r.card.ring_frames() - 400;
    r.card.drain((over / 128) as u32);
    let left = r.card.ring_frames() as i64 - 320;
    assert!((1..=208).contains(&left), "{left}");
    let wants = (left * 10_000 / 96).max(5_000);
    assert!((wait(&mut r, at) - wants).abs() <= 1);
}

/// #289 review M3: the program's standby silence, and a block that was none,
/// come with the next stamp: nothing is late and nothing jumps, and the step
/// between sound and silence still goes out under fades, both ways.
#[test]
fn sound_and_silence_on_consecutive_stamps_meet_under_fades() {
    for substituted in [false, true] {
        let mut rig = Rig::new(0);
        for k in 1..40 {
            while rig.wake + MS < ahead(k) {
                rig.step(rig.wake + MS, None);
            }
            let samples = (!(16..25).contains(&k)).then(|| {
                (0..1_600)
                    .flat_map(|i| {
                        let t = (k * 1_600 + i) as f64 / 48_000.0;
                        [((t * 100.0 * std::f64::consts::TAU).sin() * 0.5) as f32; 2]
                    })
                    .collect()
            });
            let block = ProgramBlock {
                due_100ns: T0 + k * SLOT,
                substituted: substituted && samples.is_none(),
                samples,
            };
            rig.step(ahead(k), Some(block));
        }
        let worst = rig.worst_step();
        println!("MEASURE asio 96000 substituted {substituted}: {worst}");
        // The sine's own slope at 96 kHz and a 5 ms fade of it.
        assert!(worst < 0.5 * (0.0066 + 0.0021), "{worst}");
        let s = rig.out.snapshot().status;
        assert_eq!((s.late_blocks, s.hard_recentres, s.underruns), (0, 0, 0));
        let quiet = rig.silences().into_iter().max().unwrap();
        // Nine slots, less the change's fades and the resampler's window.
        assert!((27_000..29_800).contains(&quiet), "{quiet}");
    }
}
