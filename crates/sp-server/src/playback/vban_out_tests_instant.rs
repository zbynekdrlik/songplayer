//! #289 step 4: the instant a VBAN output's sound leaves the PC, measured on
//! its datagrams: one impulse in the program, the real sender, and the packet
//! and frame it leaves in. The figures of [`BEFORE`] were measured with this
//! rig on `b21e548a`, where a packet left at the stamp + L + the converter's
//! padded delay.

use super::tests::{FakeClock, RecordingSink, active_config};
use super::*;
use crate::playback::asio_out::round_ms;
use crate::playback::audio_out_block::ProgramBlock;
use crate::playback::vban_packet::VBAN_HEADER_LEN;
use sp_core::audio_outputs::{RateChoice, SUPPORTED_RATES, VbanSampleFormat};

const D: i64 = 17_900_000_000_000_000;
const SLOT: i64 = 333_333;
/// The block that carries the impulse, and the impulse's frame in it.
const AT: (i64, usize) = (5, 800);

/// Each rate's instant after the stamp, ms, before step 4 (delay 0): with
/// `audio_low_latency` off, and on.
pub(super) const BEFORE: [(u32, f64, f64); 5] = [
    (44_100, 83.3332, 17.6983),
    (48_000, 66.6665, 14.9999),
    (88_200, 83.3219, 17.6984),
    (96_000, 83.3228, 17.6979),
    (192_000, 83.3281, 17.7031),
];

pub(super) fn entry(rate: u32) -> OutputEntry {
    let mut entry = OutputEntry::vban(
        "out-2",
        "lv1",
        VbanDest {
            host: "h".into(),
            port: 6980,
            stream_name: "sp".into(),
            format: VbanSampleFormat::Float32,
        },
    );
    entry.rate = RateChoice::Fixed(rate);
    entry
}

/// When the impulse leaves after its stamp, ms.
pub(super) fn instant_ms(out: &VbanOut) -> f64 {
    out.set_config(active_config(&["10.0.0.1:6980"]));
    let mut clock = FakeClock::at(D - SLOT);
    let mut sink = RecordingSink::on(&clock);
    let mut sender = VbanSender::for_out(out);
    for k in 0..12 {
        let mut samples = vec![0.0f32; 3200];
        if k == AT.0 {
            samples[AT.1 * 2] = 1.0;
            samples[AT.1 * 2 + 1] = 1.0;
        }
        let block = ProgramBlock {
            due_100ns: D + k * SLOT,
            samples: Some(samples.into()),
            substituted: false,
        };
        sender.send_block(out, &block, &mut sink, &mut clock);
    }
    assert_eq!(out.status().late_sends, 0);
    let rate = f64::from(out.format().rate_hz());
    let mut peak = (0.0f32, 0.0f64);
    for (sent, _, packet) in &sink.sent {
        // FLOAT32 stereo: 8 bytes a frame.
        for (i, f) in packet[VBAN_HEADER_LEN..]
            .as_chunks::<8>()
            .0
            .iter()
            .enumerate()
        {
            let x = f32::from_le_bytes([f[0], f[1], f[2], f[3]]).abs();
            if x > peak.0 {
                peak = (x, (sent - D) as f64 + i as f64 * 1e7 / rate);
            }
        }
    }
    let stamp = (AT.0 * SLOT) as f64 + AT.1 as f64 * 1e7 / 48_000.0;
    (peak.1 - stamp) / 1e4
}

/// #289 step 4's requirement for VBAN: the seeded entry's sound leaves at the
/// instant it left before, at every rate, with the low-latency switch off and
/// on, and nowhere at a delay the output cannot play.
#[test]
fn a_seeded_entry_plays_at_its_old_instant() {
    use crate::playback::audio_out_seed::vban_hidden_ms;
    assert_eq!(BEFORE.map(|(rate, ..)| rate), SUPPORTED_RATES);
    for (rate, off, on) in BEFORE {
        for (low, want) in [(false, off), (true, on)] {
            for own in [0.0, 40.0] {
                let mut entry = entry(rate);
                entry.delay_ms = round_ms(own + vban_hidden_ms(rate, low));
                let out = VbanOut::for_entry(&entry, 48_000).unwrap();
                let ms = instant_ms(&out);
                assert!(
                    (ms - want - own).abs() < 0.03,
                    "{rate} {low} {own}: {ms} for {want}"
                );
            }
        }
    }
}

/// Equal delays leave together, whatever the rate; a shorter one than the
/// output can play leaves at the least one.
#[test]
fn a_delay_counts_from_the_stamp_whatever_the_rate() {
    for rate in SUPPORTED_RATES {
        let of = |delay_ms| {
            let mut entry = entry(rate);
            entry.delay_ms = delay_ms;
            VbanOut::for_entry(&entry, 48_000).unwrap()
        };
        let ms = instant_ms(&of(85.0));
        assert!((ms - 85.0).abs() < 0.03, "{rate}: {ms}");
        let shortest = of(0.0);
        let least = shortest.timing().least_100ns as f64 / 1e4;
        let ms = instant_ms(&shortest);
        assert!((ms - least).abs() < 0.03, "{rate}: {ms} for {least}");
        assert!((15.0..=17.8).contains(&least), "{rate}: {least}");
    }
}
