//! #364: a phone or a window that stands still sends ONE unit. Its picture
//! must come from that unit, also on a busy PC.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::*;

/// 1 to 4 in 100 missed before the fix; the job runs this twice (debug, release).
const ROUNDS: usize = 100;

/// The fixture's first access unit (up to the second delimiter).
fn first_unit() -> &'static [u8] {
    let data = include_bytes!("../tests/fixtures/share_64x50.h264");
    let aud = [0u8, 0, 0, 1, 9];
    let next = data[1..].windows(aud.len()).position(|w| w == aud).unwrap() + 1;
    &data[..next]
}

/// CI run 52003758799: the first unit gave no picture, once, on a runner
/// under load. A round without one says how long its picture still took with
/// no further input.
#[test]
fn a_lone_first_unit_gives_its_picture_on_a_busy_pc() {
    let stop = AtomicBool::new(false);
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..cores * 2 {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        let missed =
            std::panic::catch_unwind(|| (0..ROUNDS).filter_map(missed_round).collect::<Vec<_>>());
        stop.store(true, Ordering::Relaxed);
        let missed = missed.expect("every round decodes");
        assert!(
            missed.is_empty(),
            "{} of {ROUNDS} rounds gave no picture at once: {missed:?}",
            missed.len()
        );
    });
}

/// `None`: the picture came at once. Else what became of it.
fn missed_round(round: usize) -> Option<String> {
    let mut decoder = MftDecoder::open().expect("the H.264 decoder MFT opens");
    let low_latency = unsafe {
        decoder
            .mft
            .GetAttributes()
            .and_then(|a| a.GetUINT32(&CODECAPI_AVLowLatencyMode))
    };
    if decoder.decode(first_unit(), 0).expect("decode").len() == 1 {
        return None;
    }
    let began = Instant::now();
    let mut late = Vec::new();
    while late.is_empty() && began.elapsed() < Duration::from_millis(500) {
        std::thread::sleep(Duration::from_millis(1));
        decoder.drain(&mut late).expect("drain");
    }
    let took = began.elapsed();
    Some(format!(
        "round {round}: {} after {took:?}, low latency {low_latency:?}, layout {:?}",
        late.len(),
        decoder.layout
    ))
}
