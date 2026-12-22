//! #289 step 4: the instant a VBAN output's sound leaves the PC, measured on
//! its datagrams: one impulse in the program, the real sender, and the packet
//! and frame it leaves in. The figures of [`BEFORE`] were measured with this
//! rig on `b21e548a`, where a packet left at the stamp + L + the converter's
//! padded delay.

use super::tests::{FakeClock, RecordingSink, active_config};
use super::*;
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

#[test]
fn the_instants_before_step_4() {
    assert_eq!(BEFORE.map(|(rate, ..)| rate), SUPPORTED_RATES);
    for (rate, off, on) in BEFORE {
        for (low, want) in [(false, off), (true, on)] {
            let out = VbanOut::for_entry_at(&entry(rate), 48_000, low).unwrap();
            let ms = instant_ms(&out);
            assert!((ms - want).abs() < 0.001, "{rate} {low}: {ms}");
        }
    }
}
