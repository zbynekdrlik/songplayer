//! #364: a phone or a window that stands still sends ONE unit. Its picture
//! must come from that unit, also on a busy PC.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::*;

/// 1 to 4 in 100 missed before the fix; the job runs this twice (debug, release).
const ROUNDS: usize = 100;

/// The fixture's access unit `n`, from its delimiter to the next one.
fn unit(n: usize) -> &'static [u8] {
    let data = include_bytes!("../tests/fixtures/share_64x50.h264");
    let aud = [0u8, 0, 0, 1, 9];
    let mut starts = (0..data.len() - aud.len()).filter(|&i| data[i..i + aud.len()] == aud);
    let start = starts.nth(n).unwrap();
    &data[start..starts.next().unwrap()]
}

/// CI run 52003758799: the first unit gave no picture, once, on a runner
/// under load. A round without one says how long its picture still took with
/// no further input.
///
/// Then the unit after one whose picture stayed inside: the picture before it
/// comes out first, and its own must not stay for that.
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
    if decoder.decode(unit(0), 0).expect("decode").len() == 1 {
        let kept = MftDecoder::input_sample(unit(1), 1).expect("a sample");
        unsafe { decoder.mft.ProcessInput(0, &kept, 0) }.expect("the unit is taken");
        std::thread::sleep(Duration::from_millis(5));
        let got = decoder.decode(unit(2), 2).expect("decode");
        let times: Vec<i64> = got.iter().map(|p| p.ts_100ns).collect();
        return (times != [1, 2])
            .then(|| format!("round {round}: units 1 and 2 gave the pictures {times:?}"));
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
