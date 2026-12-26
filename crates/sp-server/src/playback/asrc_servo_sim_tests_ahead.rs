//! #289 step 3 (design 6814927800): the closed loop of `sim_tests` with the
//! program handing each block a slot ahead of its boundary, as measured
//! (p50 70 µs … max 9.36 ms late, `Lateness::Measured`). The bar: 0
//! underruns, 0 hard re-centres and no silence over jitter, a clock step, a
//! start, a cut to a source that is not ahead, a longer delay; a hand-off
//! stall is ONE silence, its lag drained by the ratio, nothing skipped. Every
//! case runs on each output's own card, 20 ppm fast. The ASIO host's pipe
//! adds up to 1 ms ([`Lateness::Piped`]). VBAN has no card and no servo: its
//! schedule's tests are `vban_out_tests*.rs`.

use super::sim_tests::*;
use super::*;

const AHEAD: Case = Case {
    lead_s: SLOT_S,
    lateness: Lateness::Measured,
    card_ppm: 20.0,
    ..SNV
};

/// (rate, callback frames, the callback's saw on a block's latency, ms): the
/// native Dante device (dlink's 64-frame app block), Dante Virtual Soundcard,
/// Waves SoundGrid at two sizes.
const CARDS: [(f64, u64, f64); 4] = [
    (48_000.0, 64, 2.0),
    (96_000.0, 128, 2.0),
    (96_000.0, 512, 5.5),
    (48_000.0, 256, 5.5),
];
/// The longest callback inside the servo's envelope: 21.3 ms.
const LONG: (f64, u64, f64) = (48_000.0, 1_024, 20.0);

fn on(card: (f64, u64, f64), c: Case) -> Outcome {
    let (rate, buffer, _) = card;
    run(Case { rate, buffer, ..c })
}

/// (underruns, silences, hard re-centres), after what holds in every case:
/// the ±300 ppm budget, the 5 ppm/s slew, no skip asked twice.
fn faults(o: &Outcome) -> (u64, u64, u64) {
    assert!(o.max_abs_ppm <= MAX_PPM, "{o:?}");
    assert!(o.worst_slew_excess <= 1e-9, "{o:?}");
    assert_eq!(o.asked_while_pending, 0, "{o:?}");
    (o.underruns, o.silences, o.hard_recentres)
}

/// Nothing is heard of `c` on any card, and nothing moves: every block
/// within the callback's saw of its instant.
fn assert_unheard(what: &str, c: Case) {
    for card in CARDS.into_iter().chain([LONG]) {
        let o = on(card, c);
        assert_eq!(faults(&o), (0, 0, 0), "{what} {card:?}: {o:?}");
        assert!(o.worst_latency_err_ms <= card.2, "{what} {card:?}: {o:?}");
        assert!((o.final_ppm - 20.0).abs() <= 5.0, "{what} {card:?}: {o:?}");
    }
}

#[test]
fn the_measured_hand_off_is_unheard_on_every_card() {
    assert_unheard("measured", AHEAD);
}

#[test]
fn the_hosts_pipe_is_unheard() {
    let c = Case {
        lateness: Lateness::Piped,
        ..AHEAD
    };
    assert_unheard("piped", c);
}

/// Single blocks up to 40 ms late.
#[test]
fn single_late_blocks_are_unheard() {
    let c = Case {
        lateness: Lateness::Singles,
        ..AHEAD
    };
    assert_unheard("singles", c);
}

/// The old sender's hand-off (10–33 ms, singles to 80 ms, clumps), which
/// cost a source that is not ahead 14–18 silences: the slot ahead takes it
/// whole on every card but the longest callback's.
#[test]
fn the_pessimistic_hand_off_is_unheard_with_a_slot_ahead() {
    for card in CARDS {
        let o = on(
            card,
            Case {
                lateness: Lateness::Realistic,
                ..AHEAD
            },
        );
        assert_eq!(faults(&o), (0, 0, 0), "{card:?}: {o:?}");
    }
}

/// The regression of 7183138409: at a start the fill of a boundary and the
/// playlist's first block, a slot ahead, come at one instant.
#[test]
fn a_start_pair_handed_together_is_unheard() {
    let c = Case {
        at_boundary: Some((0.0, 0.02)),
        ..AHEAD
    };
    assert_unheard("start", c);
}

/// A cut to the screen share, a pause or a seek the program fills: 10 s of
/// blocks handed at their boundary, then a slot ahead again (the last of
/// the one and the first of the other at one instant). The output's instant
/// does not move.
#[test]
fn a_cut_to_a_source_that_is_not_ahead_and_back_is_unheard() {
    let c = Case {
        at_boundary: Some((300.0, 310.0)),
        ..AHEAD
    };
    assert_unheard("cut", c);
}

/// A changed `delay_ms` rebuilds the output: it runs at the new target from
/// its first block. 300 ms more, over the 330 ms stall: not heard at all.
#[test]
fn a_longer_delay_holds_its_target_and_rides_a_stall_out() {
    let c = Case {
        target_100ns: BASE_LATENCY_100NS + 3_000_000,
        stall_at_s: Some(500.0),
        stall_s: 0.330,
        worker_awake: true,
        ..AHEAD
    };
    assert_unheard("delay 300", c);
}

/// A date step's remainder (forward, up to a slot) is slewed; back within
/// 2 ms in 150 s on the cards whose own saw is under it.
#[test]
fn a_33_ms_forward_step_is_slewed_with_no_silence() {
    for card in CARDS.into_iter().chain([LONG]) {
        for phase in [0.0, 0.35, 0.7] {
            let o = on(
                card,
                Case {
                    step_s: 0.033,
                    step_at_s: 400.0 + phase,
                    ..AHEAD
                },
            );
            assert_eq!(faults(&o), (0, 0, 0), "{card:?} {phase}: {o:?}");
            if card.2 <= 2.0 {
                let back = o.out_of_band_s.expect("the step moved the latency");
                assert!(back <= 150.0, "{back} s: {o:?}");
            }
        }
    }
}

/// A boundary that never comes: its own slot of silence, one insert under
/// fades (the floor), and no block after it off its instant.
#[test]
fn a_missing_boundary_is_one_insert_in_its_place() {
    for card in CARDS.into_iter().chain([LONG]) {
        let o = on(
            card,
            Case {
                step_s: -0.033,
                ..AHEAD
            },
        );
        assert_eq!(faults(&o), (0, 0, 1), "{card:?}: {o:?}");
        assert!(o.worst_latency_err_ms <= card.2, "{card:?}: {o:?}");
    }
}

/// Three boundaries that never come (a 100 ms pause) run the ring down: the
/// worker's silence stretches to the next block's instant. No underrun, no
/// hard re-centre, no lag left.
#[test]
fn a_100_ms_pause_is_one_silence_and_leaves_no_lag() {
    for card in CARDS {
        let o = on(
            card,
            Case {
                step_s: -0.100,
                ..AHEAD
            },
        );
        assert_eq!(faults(&o), (0, 1, 0), "{card:?}: {o:?}");
        assert!(o.worst_latency_err_ms <= card.2, "{card:?}: {o:?}");
    }
}

/// The stall resolume-snv measured, 330 ms, at four phases of the slot, at
/// today's target and at 0: one silence. The late blocks play whole (no hard
/// re-centre, so no skip) and the ratio works the lag off: 400 s at 300 ppm
/// take 116 ms (less the climb and the card's 20 ppm).
#[test]
fn a_330_ms_stall_of_the_hand_off_is_one_silence_drained_by_the_ratio() {
    for (target_100ns, lag_ms) in [(BASE_LATENCY_100NS, 230.0), (0, 296.0)] {
        for card in CARDS {
            for phase in [0.0, 0.0083, 0.0167, 0.025] {
                let o = on(
                    card,
                    Case {
                        target_100ns,
                        stall_at_s: Some(500.0 + phase),
                        stall_s: 0.330,
                        worker_awake: true,
                        ..AHEAD
                    },
                );
                assert_eq!(faults(&o), (0, 1, 0), "{card:?} {phase}: {o:?}");
                assert!((o.max_err_ms - lag_ms).abs() <= 28.0, "{card:?}: {o:?}");
                let drained = o.max_err_ms - o.final_err_ms;
                assert!((110.0..125.0).contains(&drained), "{drained}: {o:?}");
            }
        }
    }
}

/// The worker's own thread stands still as long: no silence can be made, the
/// card runs dry (counted as underruns). The late blocks still play whole.
#[test]
fn a_330_ms_stall_of_the_worker_skips_nothing_either() {
    for card in CARDS {
        for phase in [0.0, 0.0083, 0.0167, 0.025] {
            let o = on(
                card,
                Case {
                    stall_at_s: Some(500.0 + phase),
                    stall_s: 0.330,
                    ..AHEAD
                },
            );
            assert!(o.underruns > 0, "{card:?}: {o:?}");
            let (_, silences, hard) = faults(&o);
            assert_eq!((silences, hard), (0, 0), "{card:?} {phase}: {o:?}");
            assert!(o.final_err_ms < o.max_err_ms - 110.0, "{card:?}: {o:?}");
        }
    }
}

/// The rules hold at a target of 0 (step 4: a delay equal to the device's
/// own latency): the floor follows the target, so a steady block is no
/// deficit there, and a missing boundary is one silence. The envelope is a
/// callback up to 5.3 ms.
#[test]
fn a_target_of_0_runs_the_measured_hand_off_with_no_fault() {
    for card in CARDS {
        let at_0 = Case {
            target_100ns: 0,
            ..AHEAD
        };
        let o = on(card, at_0);
        assert_eq!(faults(&o), (0, 0, 0), "{card:?}: {o:?}");
        let missing = Case {
            step_s: -0.033,
            ..at_0
        };
        let o = on(card, missing);
        assert_eq!(faults(&o), (0, 1, 0), "{card:?}: {o:?}");
        assert!(o.worst_latency_err_ms <= card.2, "{card:?}: {o:?}");
    }
}
