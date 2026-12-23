//! #233: the ASIO output's decisions — the reopen backoff (2 / 10 / 30 / 60 s,
//! reset by a 60 s run), what closes an output, the asioMessage replies
//! (iemmixer telemetry.rs), the 2 s stall, the rate admission and its note,
//! the driver buffer's note, the ring size, the latency.

use super::*;

#[test]
fn the_backoff_is_2_10_30_then_every_60_s() {
    let s: Vec<i64> = (1..=6).map(|f| backoff_100ns(f) / 10_000_000).collect();
    assert_eq!(s, vec![2, 10, 30, 60, 60, 60]);
    assert_eq!(
        backoff_100ns(0),
        20_000_000,
        "never less than the start backoff"
    );
    assert_eq!(backoff_100ns(u32::MAX), 600_000_000);
    assert_eq!(BACKOFF_S, [2, 10, 30, 60]);
}

#[test]
fn a_60_s_run_resets_the_backoff() {
    assert_eq!(STABLE_RUN_100NS, 600_000_000);
    assert_eq!(failures_after_close(3, STABLE_RUN_100NS), 1);
    assert_eq!(failures_after_close(3, STABLE_RUN_100NS - 1), 4);
    assert_eq!(failures_after_close(0, 0), 1);
    assert_eq!(failures_after_close(u32::MAX, 0), u32::MAX, "never wraps");
}

#[test]
fn a_reset_a_size_change_or_a_new_rate_closes_the_output() {
    let base = DeviceEvents::default();
    assert_eq!(close_reason(&base, 96_000.0), None);
    assert_eq!(
        close_reason(
            &DeviceEvents {
                reset: true,
                ..base
            },
            96_000.0
        ),
        Some(Reason::Reset)
    );
    assert_eq!(
        close_reason(
            &DeviceEvents {
                buffer_size_change: true,
                ..base
            },
            96_000.0
        ),
        Some(Reason::Reset)
    );
    assert_eq!(
        close_reason(
            &DeviceEvents {
                rate_changed: Some(48_000.0),
                ..base
            },
            96_000.0
        ),
        Some(Reason::RateChanged(48_000))
    );
    assert_eq!(
        close_reason(
            &DeviceEvents {
                rate_changed: Some(96_000.5),
                ..base
            },
            96_000.0
        ),
        None,
        "under 1 Hz"
    );
    assert_eq!(
        close_reason(
            &DeviceEvents {
                rate_changed: Some(96_001.0),
                ..base
            },
            96_000.0
        ),
        Some(Reason::RateChanged(96_001))
    );
    assert_eq!(
        close_reason(
            &DeviceEvents {
                rate_changed: Some(95_999.0),
                ..base
            },
            96_000.0
        ),
        Some(Reason::RateChanged(95_999)),
        "1 Hz down"
    );
    assert_eq!(
        close_reason(
            &DeviceEvents {
                resync: true,
                latencies_changed: true,
                overloads: 3,
                callbacks: 9,
                ..base
            },
            96_000.0
        ),
        None
    );
}

#[test]
fn a_zero_rate_is_a_lost_clock() {
    let lost = DeviceEvents {
        rate_changed: Some(0.0),
        ..DeviceEvents::default()
    };
    assert_eq!(close_reason(&lost, 96_000.0), Some(Reason::RateChanged(0)));
    assert_eq!(
        Reason::RateChanged(0).text(),
        "the driver lost its clock (no rate)"
    );
}

#[test]
fn no_callback_for_2_s_is_a_stall() {
    assert_eq!(STALL_100NS, 20_000_000);
    let mut w = StallWatch::default();
    assert!(!w.stalled(10, 0));
    assert!(!w.stalled(10, STALL_100NS - 1));
    assert!(w.stalled(10, STALL_100NS));
    assert!(!w.stalled(11, STALL_100NS + 5), "a callback resets it");
    assert!(!w.stalled(11, 2 * STALL_100NS + 4));
    assert!(w.stalled(11, 2 * STALL_100NS + 5));
}

#[test]
fn the_message_replies_follow_iemmixer() {
    use selector::*;
    assert_eq!(
        [
            SELECTOR_SUPPORTED,
            ENGINE_VERSION,
            RESET_REQUEST,
            BUFFER_SIZE_CHANGE,
            RESYNC_REQUEST,
            LATENCIES_CHANGED,
            SUPPORTS_TIME_INFO,
            SUPPORTS_TIME_CODE,
            OVERLOAD
        ],
        [1, 2, 3, 4, 5, 6, 7, 8, 15],
        "asio.h kAsio… (azo-sys MessageSelector)"
    );
    for supported in [
        ENGINE_VERSION,
        RESET_REQUEST,
        BUFFER_SIZE_CHANGE,
        RESYNC_REQUEST,
        LATENCIES_CHANGED,
        SUPPORTS_TIME_INFO,
        OVERLOAD,
    ] {
        assert_eq!(reply(SELECTOR_SUPPORTED, supported), 1, "{supported}");
    }
    assert_eq!(reply(SELECTOR_SUPPORTED, SUPPORTS_TIME_CODE), 0);
    assert_eq!(reply(SELECTOR_SUPPORTED, 99), 0);
    assert_eq!(reply(ENGINE_VERSION, 0), 2);
    assert_eq!(reply(RESET_REQUEST, 0), 1);
    assert_eq!(reply(RESYNC_REQUEST, 0), 1);
    assert_eq!(reply(LATENCIES_CHANGED, 0), 1);
    assert_eq!(reply(SUPPORTS_TIME_INFO, 0), 1);
    assert_eq!(
        reply(BUFFER_SIZE_CHANGE, 256),
        0,
        "never resized live: the driver then asks a reset"
    );
    assert_eq!(reply(SUPPORTS_TIME_CODE, 0), 0);
    assert_eq!(reply(OVERLOAD, 0), 0);
    assert_eq!(reply(99, 0), 0);
}

#[test]
fn the_rate_is_admitted_and_noted() {
    assert_eq!(admit_rate(96_000.0), Ok(96_000));
    assert_eq!(admit_rate(44_100.4), Ok(44_100));
    assert_eq!(admit_rate(8_000.0), Ok(8_000));
    assert_eq!(admit_rate(384_000.0), Ok(384_000));
    for bad in [7_999.0, 384_001.0, f64::NAN, f64::INFINITY, 1.0, -48_000.0] {
        assert_eq!(
            admit_rate(bad),
            Err(Reason::Refused(format!("the driver reports {bad} Hz"))),
            "{bad}"
        );
    }
    assert_eq!(rate_note(96_000, 96_000), None);
    assert_eq!(
        rate_note(48_000, 96_000).as_deref(),
        Some("the driver runs at 48000 Hz, the network at 96000 Hz")
    );
}

#[test]
fn a_driver_buffer_over_a_third_of_a_slot_is_noted() {
    // Lane 2's envelope: ≤ 512 frames at 48 kHz, ≤ 1024 at 96 kHz.
    assert_eq!(buffer_note(512, 48_000), None);
    assert_eq!(buffer_note(1_024, 96_000), None);
    assert_eq!(buffer_note(490, 44_100), None, "exactly 1/90 s");
    assert!(buffer_note(491, 44_100).is_some());
    assert_eq!(
        buffer_note(2_048, 48_000).as_deref(),
        Some(
            "the driver's buffer of 2048 frames (42.7 ms) is over a third of a grid slot \
             (11.1 ms): the drift servo may re-centre often"
        )
    );
}

#[test]
fn the_ring_holds_the_target_the_longest_lag_the_lead_and_a_block() {
    // 66.67 ms + (11 + 1) × 33.33 ms = 466.67 ms at 96 kHz = 44_800 frames,
    // + one block out (3_210)
    assert_eq!(
        ring_capacity_frames(96_000.0, 666_666, 3_210),
        44_800 + 3_210
    );
    assert_eq!(
        ring_capacity_frames(48_000.0, 1_666_666, 1_610),
        27_200 + 1_610
    );
    // Exactly one slot of lead: 100 ns more would round to 44 800.
    assert_eq!(ring_capacity_frames(96_000.0, 666_618, 0), 44_799);
}

#[test]
fn the_latency_adds_the_resampler_and_the_driver() {
    let ms = asio_latency_ms(66.7, 256, 128, 96_000.0);
    assert!((ms - (66.7 + 2.6667 + 1.3333)).abs() < 1e-3, "{ms}");
    let ms = asio_latency_ms(70.0, 128, 64, 48_000.0);
    assert!((ms - 74.0).abs() < 1e-9, "{ms}");
}

#[test]
fn every_reason_has_a_code_and_a_text() {
    let reasons = [
        (
            Reason::NotFound {
                present: vec!["Blackmagic ASIO".into(), "ASIO4ALL v2".into()],
            },
            "not_found",
            "the driver is not registered (present: Blackmagic ASIO, ASIO4ALL v2)",
        ),
        (
            Reason::NotFound { present: vec![] },
            "not_found",
            "the driver is not registered (present: none)",
        ),
        (
            Reason::Busy("init failed".into()),
            "busy",
            "the driver refused to start (in use by another program?): init failed",
        ),
        (Reason::Refused("x".into()), "refused", "x"),
        (Reason::Failed("y".into()), "failed", "y"),
        (Reason::Reset, "reset", "the driver asked for a reset"),
        (
            Reason::RateChanged(48_000),
            "rate_changed",
            "the driver's rate changed to 48000 Hz",
        ),
        (
            Reason::Stalled,
            "stalled",
            "no callback from the driver for 2 s",
        ),
        (
            Reason::WindowsOnly,
            "windows_only",
            "ASIO runs on Windows only",
        ),
        (
            Reason::HostDown("it exited".into()),
            "host_down",
            "the ASIO host process (sp-audio-host) is not running: it exited",
        ),
    ];
    for (r, code, text) in reasons {
        assert_eq!((r.code(), r.text().as_str()), (code, text));
    }
}

/// The dashboard reads a waiting ASIO output's reason by its code
/// (`sp_core::audio_outputs::asio_reason_sk`): every code has its Slovak.
#[test]
fn every_reason_code_has_its_slovak_on_the_dashboard() {
    let reasons = [
        Reason::NotFound { present: vec![] },
        Reason::Busy(String::new()),
        Reason::Refused(String::new()),
        Reason::Failed(String::new()),
        Reason::Reset,
        Reason::RateChanged(0),
        Reason::RateChanged(48_000),
        Reason::Stalled,
        Reason::WindowsOnly,
        Reason::Held,
        Reason::Parked,
        Reason::NoClock,
        Reason::ClockOffRate,
        Reason::HostDown(String::new()),
        Reason::Place(NoPlace::NoAdapter {
            nic: String::new(),
            present: vec![],
        }),
        Reason::Place(NoPlace::NoAddress { nic: String::new() }),
        Reason::Place(NoPlace::Settling {
            nic: String::new(),
            ip: std::net::Ipv4Addr::LOCALHOST,
        }),
        Reason::Place(NoPlace::ManyAddresses {
            nic: String::new(),
            count: 2,
        }),
        Reason::AddressChanged,
    ];
    // One reason of every variant: a new variant fails to compile here (no
    // wildcard) until it is listed above (review round 5).
    let variant = |r: &Reason| match r {
        Reason::NotFound { .. } => 0,
        Reason::Busy(_) => 1,
        Reason::Refused(_) => 2,
        Reason::Failed(_) => 3,
        Reason::Reset => 4,
        Reason::RateChanged(_) => 5,
        Reason::Stalled => 6,
        Reason::WindowsOnly => 7,
        Reason::Held => 8,
        Reason::Parked => 9,
        Reason::NoClock => 10,
        Reason::HostDown(_) => 11,
        Reason::ClockOffRate => 12,
        Reason::Place(_) => 13,
        Reason::AddressChanged => 14,
    };
    let listed: std::collections::BTreeSet<usize> = reasons.iter().map(variant).collect();
    assert_eq!(listed.len(), 15, "every variant is listed");
    for r in reasons {
        // #382: the adapter's reasons come from a Dante output alone.
        let sk = if r.looks_again() {
            sp_core::dante_status::dante_reason_sk(r.code())
        } else {
            sp_core::audio_outputs::asio_reason_sk(r.code())
        };
        assert_ne!(sk, "neznámy dôvod", "{r:?}");
    }
}

/// #233 review round 2: a lost clock and a driver another output still
/// holds have their own codes, so the dashboard says what happened (not
/// "the rate changed" / "another program uses it").
#[test]
fn a_lost_clock_and_a_held_driver_have_their_own_codes() {
    let lost = Reason::RateChanged(0);
    assert_eq!(
        (lost.code(), lost.text().as_str()),
        ("clock_lost", "the driver lost its clock (no rate)")
    );
    assert_eq!(Reason::RateChanged(1).code(), "rate_changed");
    assert_eq!(
        (Reason::Held.code(), Reason::Held.text().as_str()),
        (
            "held",
            "another SongPlayer output still holds the driver (the output this one replaces is releasing it)"
        )
    );
    for r in [lost, Reason::Held] {
        assert_ne!(
            sp_core::audio_outputs::asio_reason_sk(r.code()),
            "neznámy dôvod",
            "{r:?}"
        );
    }
}

/// #233 review round 3: a driver reporting (under) 1 Hz has no clock — a
/// reopen during a clock loss reads as one, not as a refused rate.
#[test]
fn a_rate_under_1_hz_is_a_lost_clock() {
    for lost in [0.0, -0.0, 0.999, -0.5] {
        assert_eq!(admit_rate(lost), Err(Reason::RateChanged(0)), "{lost}");
    }
    assert_eq!(
        admit_rate(1.0),
        Err(Reason::Refused("the driver reports 1 Hz".into())),
        "1 Hz is a rate, refused as one"
    );
}

/// #233 review round 3: before the servo measured its first window (its
/// latency reads 0) the output's latency is unknown, 0 — never the
/// resampler's and the driver's few ms alone.
#[test]
fn the_latency_is_0_until_the_servo_measured_a_window() {
    assert_eq!(asio_latency_ms(0.0, 256, 128, 96_000.0), 0.0);
}

/// The owner's ruling (#233, 8.10.2026): a driver that opens and gives no
/// clock waits with its own reason, in Slovak on the dashboard: the driver
/// gives no clock, e.g. DVS not running or no Dante PTP clock.
#[test]
fn a_driver_with_no_clock_has_its_own_code() {
    assert_eq!(
        (Reason::NoClock.code(), Reason::NoClock.text().as_str()),
        (
            "no_clock",
            "the driver gives no clock (no callback since it opened): e.g. Dante Virtual Soundcard is not running, or there is no Dante PTP clock"
        )
    );
    assert_eq!(
        sp_core::audio_outputs::asio_reason_sk(Reason::NoClock.code()),
        "ovládač nedáva hodiny — napr. DVS nebeží alebo chýbajú hodiny Dante PTP"
    );
}

/// The owner's ruling (#233, 8.10.2026): a running output whose driver has
/// not ticked since it opened waits for its clock from 2 s after the open
/// (once per wait: `waiting` then holds it) and is opened again every 60 s
/// after an open; the first tick ends a wait; a driver that ticks is the
/// stall watch's. Every edge, both sides.
#[test]
fn a_driver_that_does_not_tick_waits_for_its_clock_and_reopens_every_60_s() {
    use ClockStep::*;
    assert_eq!(
        (NO_CLOCK_100NS, NO_CLOCK_REOPEN_100NS),
        (20_000_000, 600_000_000)
    );
    // (ticks, primed, waiting, since the open, the decision). Review round
    // 10: a tick before the priming while waiting (a burst at a reopen) is
    // no clock; before the priming of a first open it is a tick.
    let table = [
        (1, true, false, 0, Ticking),
        (1, false, false, 0, Ticking),
        (1, true, false, 700_000_000, Ticking),
        (1, true, true, 0, ClockArrived),
        (u64::MAX, true, true, 700_000_000, ClockArrived),
        (1, false, true, 0, Quiet),
        (u64::MAX, false, true, 700_000_000, Quiet),
        (0, true, false, 0, Quiet),
        (0, false, false, 19_999_999, Quiet),
        (0, true, false, 20_000_000, StartsWaiting),
        (0, false, false, 599_999_999, StartsWaiting),
        (0, true, true, 20_000_000, Quiet),
        (0, false, true, 599_999_999, Quiet),
        (0, true, true, 600_000_000, Reopen),
        (0, false, false, 600_000_000, Reopen),
        (0, true, true, i64::MAX, Reopen),
    ];
    for (ticks, primed, waiting, since, want) in table {
        assert_eq!(
            clock_step(ticks, primed, waiting, since),
            want,
            "{ticks} {primed} {waiting} {since}"
        );
    }
}

/// #233 review round 4: a parked driver has its own reason (no retry can
/// succeed; only a restart helps), with its Slovak on the dashboard.
#[test]
fn a_parked_driver_has_its_own_code() {
    assert_eq!(
        (Reason::Parked.code(), Reason::Parked.text().as_str()),
        (
            "parked",
            "a driver callback did not return for 1 s: the driver is parked until SongPlayer restarts"
        )
    );
    assert_ne!(
        sp_core::audio_outputs::asio_reason_sk(Reason::Parked.code()),
        "neznámy dôvod"
    );
}

/// #233 review round 4: ONE lost-clock predicate — a report under 1 Hz
/// closes as a lost clock (never "the rate changed to 1 Hz"), like a read
/// under 1 Hz; ASE_NoClock from `getSampleRate` is one too.
#[test]
fn a_report_under_1_hz_closes_as_a_lost_clock_and_no_clock_is_one() {
    for r in [0.6, 0.999, -0.5] {
        let ev = DeviceEvents {
            rate_changed: Some(r),
            ..DeviceEvents::default()
        };
        assert_eq!(
            close_reason(&ev, 96_000.0),
            Some(Reason::RateChanged(0)),
            "{r}"
        );
    }
    let one = DeviceEvents {
        rate_changed: Some(1.0),
        ..DeviceEvents::default()
    };
    assert_eq!(close_reason(&one, 96_000.0), Some(Reason::RateChanged(1)));
    assert!(lost_clock(0.999) && !lost_clock(1.0) && !lost_clock(-1.0));
    assert_eq!(sample_rate_error(-995), Some(Reason::RateChanged(0)));
    assert_eq!(
        sample_rate_error(-1000),
        None,
        "ASE_NotPresent stays the glue's"
    );
    assert_eq!(
        sample_rate_error(-999),
        None,
        "ASE_HWMalfunction stays the glue's"
    );
}

/// #233 release review: only an absent `HKLM\SOFTWARE\ASIO` (a file or path
/// not found) is an empty driver list; access denied or any other failure
/// is not.
#[test]
fn only_an_absent_registry_key_is_an_empty_driver_list() {
    assert_eq!(HRESULT_FILE_NOT_FOUND, -2_147_024_894);
    assert_eq!(HRESULT_PATH_NOT_FOUND, -2_147_024_893);
    assert!(registry_key_absent(HRESULT_FILE_NOT_FOUND));
    assert!(registry_key_absent(HRESULT_PATH_NOT_FOUND));
    for other in [
        0,
        0x8007_0005_u32 as i32,
        0x8007_0001_u32 as i32,
        0x8007_0004_u32 as i32,
    ] {
        assert!(!registry_key_absent(other), "{other:#x}");
    }
}

/// #233 (PP's SoundGrid pops): a buffer switch more than two periods after
/// the one before is late, one under a quarter of a period after it fast (a
/// catch-up burst); both bounds are normal.
#[test]
fn a_callback_gap_is_late_over_two_periods_and_fast_under_a_quarter() {
    use crate::playback::asrc_servo::frames_to_100ns;
    let p = 10_000;
    assert_eq!(callback_gap_kind(20_001, p), GapKind::Late);
    assert_eq!(callback_gap_kind(20_000, p), GapKind::Normal);
    assert_eq!(callback_gap_kind(10_000, p), GapKind::Normal);
    assert_eq!(callback_gap_kind(2_500, p), GapKind::Normal);
    assert_eq!(callback_gap_kind(2_499, p), GapKind::Fast);
    assert_eq!(callback_gap_kind(0, p), GapKind::Fast);
    // DVS's 128 frames at 96 kHz: a period of 1.3333 ms.
    let dvs = frames_to_100ns(128, 96_000.0);
    assert_eq!(dvs, 13_333);
    assert_eq!(callback_gap_kind(26_667, dvs), GapKind::Late);
    assert_eq!(callback_gap_kind(26_666, dvs), GapKind::Normal);
    assert_eq!(callback_gap_kind(3_334, dvs), GapKind::Normal);
    assert_eq!(callback_gap_kind(3_333, dvs), GapKind::Fast);
}

/// #285: a Dante device takes the program's 48 kHz by design and dlink
/// converts to the network, so there is no rate difference to name.
#[test]
fn a_dante_output_has_no_rate_note_and_an_asio_driver_keeps_it() {
    assert_eq!(output_rate_note(OutputType::Dante, 48_000, 96_000), None);
    assert_eq!(
        output_rate_note(OutputType::Asio, 48_000, 96_000),
        rate_note(48_000, 96_000)
    );
}

/// #289: a ring above one callback + 2 ms needs no silence; at or under it,
/// up to 5 ms past that mark. The worker's wait ends where the mark does.
#[test]
fn silence_starts_a_callback_and_2_ms_before_the_ring_is_dry() {
    // 128 frames at 96 kHz: the mark is 128 + 192 = 320 frames.
    assert_eq!(conceal_frames(321, 128, 96_000.0), 0);
    assert_eq!(conceal_frames(320, 128, 96_000.0), 480);
    assert_eq!(conceal_frames(0, 128, 96_000.0), 800);
    // 64 frames at 48 kHz (dlink's app block): 64 + 96.
    assert_eq!(conceal_frames(161, 64, 48_000.0), 0);
    assert_eq!(conceal_frames(100, 64, 48_000.0), 60 + 240);
    // 480 frames over the mark are 5 ms; far over it, a poll; at the mark
    // and just over it, half a ms.
    assert_eq!(conceal_wait_100ns(800, 128, 96_000.0), 50_000);
    assert_eq!(conceal_wait_100ns(9_600, 128, 96_000.0), POLL_100NS);
    assert_eq!(conceal_wait_100ns(330, 128, 96_000.0), 5_000);
    assert_eq!(conceal_wait_100ns(0, 128, 96_000.0), 5_000);
}

#[test]
fn a_blocks_margin_is_the_ring_less_one_callback() {
    assert_eq!(ring_margin_100ns(1_088, 128, 96_000.0), 100_000);
    assert_eq!(ring_margin_100ns(32, 128, 96_000.0), -10_000);
}

/// #382: the named adapter holds another address: the device starts again.
#[test]
fn a_changed_address_closes_the_output_and_has_its_code() {
    let ev = DeviceEvents {
        address_changed: true,
        ..Default::default()
    };
    assert_eq!(close_reason(&ev, 48_000.0), Some(Reason::AddressChanged));
    assert_eq!(Reason::AddressChanged.code(), "address_changed");
    assert!(
        Reason::AddressChanged
            .text()
            .contains("another IPv4 address")
    );
    assert!(Reason::AddressChanged.looks_again());
    let place = Reason::Place(crate::dante_guard::leg::NoPlace::NoAddress {
        nic: "Dante70".into(),
    });
    assert_eq!(place.code(), "no_address");
    assert_eq!(
        place.text(),
        "the network adapter \"Dante70\" has no IPv4 address yet"
    );
    assert!(place.looks_again());
    assert!(!Reason::Reset.looks_again());
    assert_eq!(LOOK_AGAIN_100NS, 20_000_000);
}
