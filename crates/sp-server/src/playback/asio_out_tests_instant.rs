//! #289 step 4: the instant an ASIO / Dante output's sound leaves the
//! device, measured on what the card plays: one impulse in the program, the
//! real worker, servo, resampler, splice and ring under a scripted card. The
//! figures of [`BEFORE`] were measured with this rig on `b21e548a`, where the
//! output played at the stamp + 66.6666 ms + the resampler + the device.

use super::fake::FakeDevice;
use super::*;
use crate::playback::audio_out_block::ProgramBlock;
use sp_core::audio_outputs::{AsioDest, OutputEntry};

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

pub(super) fn entry(delay_ms: u32) -> OutputEntry {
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

#[test]
fn the_instants_before_step_4() {
    for (c, want) in BEFORE {
        let out = AsioOut::for_entry(&entry(0)).unwrap();
        let ms = instant_ms(&out, c);
        assert!((ms - want).abs() < 0.001, "{c:?}: {ms}");
    }
}
