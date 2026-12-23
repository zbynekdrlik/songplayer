//! #289 step 4: the instant an ASIO / Dante output's sound leaves the
//! device, measured on what the card plays: one impulse in the program, the
//! real worker, servo, resampler, splice and ring under a scripted card. The
//! figures of [`BEFORE`] were measured with this rig on `b21e548a`, where the
//! output played at the stamp + 66.6666 ms + the resampler + the device.

use super::fake::FakeDevice;
use super::*;
use crate::playback::audio_out_block::ProgramBlock;
use sp_core::audio_outputs::AsioDest;

const T0: i64 = 17_900_000_000_000_000;
const SLOT: i64 = 333_333;
/// The block that carries the impulse, and the impulse's frame in it.
const AT: (i64, usize) = (60, 800);

/// A card: its rate, its callback, its output latency (frames).
#[derive(Clone, Copy, Debug)]
pub(super) struct Card {
    pub rate: f64,
    pub buffer: u32,
    pub latency: u32,
}

/// The cards an output meets here, each with the impulse's instant after its
/// own stamp, ms, before step 4 (delay 0).
pub(super) const BEFORE: [(Card, f64); 4] = [
    (card(48_000.0, 64, 719), 85.1270),
    (card(96_000.0, 128, 128), 71.4916),
    (card(48_000.0, 512, 1_024), 100.8145),
    (card(44_100.0, 256, 300), 81.4306),
];

const fn card(rate: f64, buffer: u32, latency: u32) -> Card {
    Card {
        rate,
        buffer,
        latency,
    }
}

pub(super) fn entry(delay_ms: f64) -> OutputEntry {
    let mut entry = OutputEntry::asio(
        "out-3",
        "Card",
        AsioDest {
            driver: "Card".into(),
            channels: [0, 1],
            loop_check: false,
        },
    );
    entry.delay_ms = delay_ms;
    entry
}

/// When the impulse leaves the device after its stamp, ms.
pub(super) fn instant_ms(out: &AsioOut, c: Card) -> f64 {
    let mut card = FakeDevice::answering(vec![Ok(Opened {
        rate: c.rate,
        buffer_frames: c.buffer,
        out_channels: 2,
        sample: AsioSample::Int32,
    })]);
    card.latency = c.latency;
    let mut worker = AsioWorker::new(T0);
    let mut wake = T0 + worker.step(out, &mut card, T0, None);
    let period = f64::from(c.buffer) * 1e7 / c.rate;
    let mut callbacks = 0u32;
    let mut step = |at: i64, block: Option<ProgramBlock>| {
        let due = ((at - T0) as f64 / period) as u32;
        card.drain(due - callbacks);
        callbacks = due;
        at + worker.step(out, &mut card, at, block).max(1)
    };
    for k in 1..90 {
        // A slot ahead of the stamp, 0.5 ms late.
        let at = T0 + (k - 1) * SLOT + 5_000;
        while wake < at {
            wake = step(wake, None);
        }
        let mut samples = vec![0.0f32; 3200];
        if k == AT.0 {
            samples[AT.1 * 2] = 1.0;
            samples[AT.1 * 2 + 1] = 1.0;
        }
        wake = step(
            at,
            Some(ProgramBlock {
                due_100ns: T0 + k * SLOT,
                samples: Some(samples.into()),
                substituted: false,
            }),
        );
    }
    assert_eq!(card.underruns, 0, "{c:?}");
    let left: Vec<f32> = card.played.iter().step_by(2).copied().collect();
    let peak = (0..left.len())
        .max_by(|&a, &b| left[a].abs().total_cmp(&left[b].abs()))
        .unwrap();
    // The last callback's frames end one period after it.
    let end = f64::from(callbacks + 1) * period;
    let played = end - (left.len() - peak) as f64 * 1e7 / c.rate;
    let stamp = (AT.0 * SLOT) as f64 + AT.1 as f64 * 1e7 / 48_000.0;
    (played - stamp) / 1e4 + f64::from(c.latency) * 1e3 / c.rate
}

/// What the entry's delay says it is: the seed of a card, computed as the
/// design has it (two slots + the resampler's 128 frames at 48 kHz + the
/// device), rounded to a thousandth.
fn seed_ms(c: Card) -> f64 {
    let asrc = Asrc::new(c.rate).unwrap().delay_frames();
    round_ms(66.6666 + (asrc as f64 + f64::from(c.latency)) * 1e3 / c.rate)
}

/// #289 step 4's requirement: an entry from before plays at the same instant,
/// before its device's latency was known, and as the settled entry, for each
/// card.
#[test]
fn an_entry_from_before_plays_at_its_old_instant_settled_or_not() {
    for (c, want) in BEFORE {
        let old = AsioOut::for_entry(&fake::from_before(entry(0.0))).unwrap();
        let ms = instant_ms(&old, c);
        assert!((ms - want).abs() < 0.001, "{c:?}: {ms}");
        // It found its delay from the stamp on the way.
        let settled = old.snapshot().status.stamp_delay_ms.expect("settled");
        assert_eq!(settled, seed_ms(c), "{c:?}");
        assert_eq!(old.delay(), OutputDelay::Stamp(settled));
        let now = AsioOut::for_entry(&entry(settled)).unwrap();
        let ms = instant_ms(&now, c);
        assert!((ms - want).abs() < 0.03, "{c:?}: {ms} for {want}");
    }
}

/// The delay an entry had is inside its seed.
#[test]
fn an_old_delay_is_kept_in_the_seed() {
    let (c, want) = BEFORE[0];
    let old = AsioOut::for_entry(&fake::from_before(entry(40.0))).unwrap();
    let ms = instant_ms(&old, c);
    assert!((ms - want - 40.0).abs() < 0.03, "{ms}");
    let settled = old.snapshot().status.stamp_delay_ms.unwrap();
    assert_eq!(settled, round_ms(seed_ms(c) + 40.0));
}

/// Equal delays sound together, whatever the card adds of its own.
#[test]
fn a_delay_counts_from_the_stamp_whatever_the_card() {
    for (c, want) in BEFORE {
        let out = AsioOut::for_entry(&entry(120.5)).unwrap();
        let ms = instant_ms(&out, c);
        assert!(
            (ms - (want - seed_ms(c)) - 120.5).abs() < 0.05,
            "{c:?}: {ms}"
        );
        assert_eq!(out.snapshot().status.stamp_delay_ms, Some(120.5));
    }
}

/// A delay under what the card can play plays at the least one: no gap, no
/// late block, no re-centre, and the least one is shown.
#[test]
fn a_delay_too_short_plays_at_the_least_one_with_no_fault() {
    for (c, want) in BEFORE {
        let out = AsioOut::for_entry(&entry(0.0)).unwrap();
        let ms = instant_ms(&out, c);
        let s = out.snapshot().status;
        let least = s.min_delay_ms.expect("the card is open");
        assert!(
            (ms - (want - seed_ms(c)) - least).abs() < 0.05,
            "{c:?}: {ms}"
        );
        assert!(least < seed_ms(c), "never later than it played before");
        assert_eq!(
            (s.late_blocks, s.hard_recentres, s.underruns, s.overflows),
            (0, 0, 0, 0),
            "{c:?}"
        );
    }
}
