//! #289: an ASIO / Dante output that is stopped (its entry changed, went off,
//! was removed) ends in silence: the real worker loop under a card that plays
//! by the same clock the loop sleeps on.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use super::fake::FakeDevice;
use super::tests_instant::entry;
use super::*;
use crate::playback::asio_loop::LoopTaps;

const T0: i64 = 17_900_000_000_000_000;
const SLOT: i64 = 333_333;
const MS: i64 = 10_000;
/// A poll of the worker is this much later on the clock.
const STEP: i64 = 5 * MS;

/// The clock: a sleep moves it on.
struct Clock(Arc<AtomicI64>);

impl VbanClock for Clock {
    fn now_100ns(&mut self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
    fn sleep_100ns(&mut self, d_100ns: i64) {
        self.0.fetch_add(d_100ns, Ordering::SeqCst);
    }
    fn slew_owed_100ns(&self) -> i64 {
        0
    }
}

/// What the card does once the output is stopped.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Then {
    Plays,
    /// Takes nothing more (a driver that died).
    Dead,
    /// Asks for a reset.
    Reset,
}

/// The scene: until the stop each poll of the worker moves the clock on and
/// hands the output the program's next block a slot ahead; the card takes its
/// callbacks by the clock.
struct Scene {
    card: FakeDevice,
    out: Arc<AsioOut>,
    now: Arc<AtomicI64>,
    started_at: i64,
    /// Blocks handed over so far, and how many before the stop.
    blocks: i64,
    stop_after: i64,
    stopped_at: i64,
    closed_at: i64,
    /// Whether the driver's clock ticks at all.
    ticks: bool,
    then: Then,
}

impl Scene {
    fn play(&mut self) {
        let now = self.now.load(Ordering::SeqCst);
        if !self.ticks || (self.stopped_at > 0 && self.then == Then::Dead) {
            return;
        }
        let rate = self.rate();
        let due =
            ((now - self.started_at) as f64 * rate / 1e7) as u64 / u64::from(self.card.buffer);
        let more = due.saturating_sub(self.card.callbacks);
        self.card.drain(more as u32);
    }

    fn rate(&self) -> f64 {
        f64::from(self.out.snapshot().status.driver_rate)
    }
}

impl AsioDevice for Scene {
    fn open(&mut self, driver: &str, channels: [u32; 2]) -> Result<Opened, Reason> {
        self.card.open(driver, channels)
    }
    fn start(&mut self, ring: rtrb::Consumer<f32>) -> Result<Started, Reason> {
        self.started_at = self.now.load(Ordering::SeqCst);
        self.card.start(ring)
    }
    fn poll(&mut self) -> DeviceEvents {
        let stopped = self.stopped_at > 0;
        if !stopped {
            let now = self.now.fetch_add(STEP, Ordering::SeqCst) + STEP;
            if self.blocks == self.stop_after {
                self.out.discard();
                self.stopped_at = now;
            } else if now >= T0 + self.blocks * SLOT {
                self.blocks += 1;
                self.out.push(ProgramBlock {
                    due_100ns: T0 + self.blocks * SLOT,
                    samples: Some(vec![0.5; 3200].into()),
                    substituted: false,
                });
            }
        }
        self.play();
        let mut ev = self.card.poll();
        ev.reset = stopped && self.then == Then::Reset;
        ev
    }
    fn consumed_frames(&self) -> u64 {
        self.card.consumed_frames()
    }
    fn underruns(&self) -> u64 {
        self.card.underruns()
    }
    fn mark_primed(&mut self) {
        self.card.mark_primed();
    }
    fn output_latency_frames(&self) -> u32 {
        self.card.output_latency_frames()
    }
    fn close(&mut self) {
        self.closed_at = self.now.load(Ordering::SeqCst);
        self.card.close();
    }
    fn tap_loop(&mut self, taps: LoopTaps) {
        self.card.tap_loop(taps);
    }
}

/// An output with `delay_ms` on a card of `rate` / `buffer` / `latency`,
/// stopped after `blocks` blocks of a steady 0.5.
fn stopped(
    (rate, buffer, latency): (f64, u32, u32),
    delay_ms: f64,
    blocks: i64,
    ticks: bool,
    then: Then,
) -> Scene {
    let mut card = FakeDevice::answering(vec![Ok(Opened {
        rate,
        buffer_frames: buffer,
        out_channels: 2,
        sample: AsioSample::Int32,
    })]);
    card.latency = latency;
    let out = Arc::new(AsioOut::for_entry(&entry(delay_ms)).unwrap());
    let now = Arc::new(AtomicI64::new(T0));
    let mut scene = Scene {
        card,
        out: out.clone(),
        now: now.clone(),
        started_at: 0,
        blocks: 0,
        stop_after: blocks,
        stopped_at: 0,
        closed_at: 0,
        ticks,
        then,
    };
    run_asio_worker(&out, &mut scene, &mut Clock(now));
    assert!(!out.is_running());
    assert_eq!(scene.card.closes, 1, "released once");
    scene
}

fn left(scene: &Scene) -> Vec<f32> {
    scene.card.played.iter().step_by(2).copied().collect()
}

/// Everything queued to the card plays, the end of it under a fade, and the
/// device has put it out before the driver closes.
#[test]
fn a_stopped_output_fades_out_before_its_driver_closes() {
    for card in [
        (48_000.0, 64, 719),
        (96_000.0, 128, 128),
        (48_000.0, 512, 1_024),
        (44_100.0, 256, 300),
        // Dante at its longest latency: more than its ring has room for.
        (96_000.0, 128, 9_600),
    ] {
        let scene = stopped(card, 120.0, 12, true, Then::Plays);
        let left = left(&scene);
        let last = left[left.len() - 1].abs();
        let steepest = left
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        println!("MEASURE asio stop {card:?}: last {last}, steepest {steepest}");
        assert!(last < 1e-6, "{card:?}: it ends at {last}");
        // 0.5 over the 5 ms fade, and the resampler's own ripple.
        assert!(steepest < 0.0045, "{card:?}: {steepest}");
        let silent = left.iter().rev().take_while(|x| x.abs() < 1e-6).count();
        assert!(silent >= card.2 as usize, "{card:?}: {silent} frames after");
        // All 12 blocks play, less half of each fade and the few ms the
        // resampler still holds.
        let sound: f32 = left.iter().sum::<f32>() / 0.5;
        let fed = 12.0 * 1_600.0 * card.0 as f32 / 48_000.0;
        let lost_ms = (fed - sound) * 1_000.0 / card.0 as f32;
        assert!((5.0..12.0).contains(&lost_ms), "{card:?}: {lost_ms} ms");
        assert_eq!(scene.card.underruns, 0, "{card:?}");
        let took = scene.closed_at - scene.stopped_at;
        assert!(took < 300 * MS, "{card:?}: {took}");
    }
}

/// The successor of the same device waits 2 s for it (`asio_state::HELD_TRIES`)
/// and the ASIO host's exit 2 s: a long delay is cut after 1 s, a card that
/// died or asks for a reset is not waited for.
#[test]
fn the_fade_out_never_holds_the_driver_long() {
    let card = (96_000.0, 128, 128);
    let took = |delay, blocks, ticks, then| {
        let scene = stopped(card, delay, blocks, ticks, then);
        (scene.closed_at - scene.stopped_at) / MS
    };
    let long = took(2_400.0, 90, true, Then::Plays);
    assert!((1_000..=1_020).contains(&long), "{long}");
    let dead = took(120.0, 12, true, Then::Dead);
    assert!(dead <= 100, "{dead}");
    assert_eq!(took(120.0, 12, true, Then::Reset), 10, "one poll");
    // Never a tick (waiting for its clock), and nothing played yet.
    assert_eq!(took(120.0, 90, false, Then::Plays), 0);
    assert_eq!(took(120.0, 0, true, Then::Plays), 0);
}

/// A card is dead after two of its callbacks and five polls (10 ms each)
/// without a frame taken, counted in whole polls.
#[test]
fn a_dead_card_is_given_two_callbacks_and_five_polls() {
    // 2 callbacks of 128 at 96 kHz are 2.7 ms; of 2 048 at 48 kHz 85.3 ms.
    for (card, polls) in [((96_000.0, 128, 128), 6), ((48_000.0, 2_048, 128), 14)] {
        let scene = stopped(card, 120.0, 12, true, Then::Dead);
        let took = (scene.closed_at - scene.stopped_at) / MS;
        assert_eq!(took, 10 * polls, "{card:?}");
    }
}

/// The output that replaces one asks for the driver while the old one still
/// fades out: it has it at most 50 ms after that one let go, not 2 s later.
#[test]
fn a_successor_opens_as_soon_as_the_driver_is_free() {
    let out = AsioOut::for_entry(&entry(120.0)).unwrap();
    // The tries of its first 2 s; then every 2 s: something keeps the driver.
    let mut card = FakeDevice::answering(vec![Err(Reason::Held); 43]);
    let mut worker = AsioWorker::new(T0);
    let mut tries = Vec::new();
    for k in 0..1_000 {
        let before = card.opened.len();
        worker.step(&out, &mut card, T0 + k * 10 * MS, None);
        if card.opened.len() > before {
            tries.push(k * 10);
        }
        let waiting = out.snapshot().status.reason_code;
        let want = (card.starts == 0).then_some("held");
        assert_eq!(waiting, want, "{k}");
    }
    let quick: Vec<i64> = (0..=40).map(|k| k * 50).collect();
    assert_eq!(tries[..41], quick);
    assert_eq!(tries[41..], [4_000, 6_000, 8_000]);
    assert_eq!(card.starts, 1);
}

/// Waiting for the output before it is no failure of the driver, and each
/// such wait has its own quick tries.
#[test]
fn a_held_driver_leaves_the_backoff_where_it_was() {
    let out = AsioOut::for_entry(&entry(120.0)).unwrap();
    let failed = || Err(Reason::Failed("x".into()));
    let mut answers = vec![Err(Reason::Held); 39];
    answers.push(failed());
    answers.extend(vec![Err(Reason::Held); 3]);
    answers.push(failed());
    let mut card = FakeDevice::answering(answers);
    let mut worker = AsioWorker::new(T0);
    let mut tries = Vec::new();
    for k in 0..1_700 {
        let before = card.opened.len();
        worker.step(&out, &mut card, T0 + k * 10 * MS, None);
        if card.opened.len() > before {
            tries.push(k * 10);
        }
    }
    // Failed at 1950: 2 s, then three quick ones, failed again: 10 s.
    assert_eq!(tries[39..], [1_950, 3_950, 4_000, 4_050, 4_100, 14_100]);
}
