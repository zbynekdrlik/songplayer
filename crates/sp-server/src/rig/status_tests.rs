//! #405: the contract's status judged from SongPlayer's own facts.

use super::*;
use crate::playback::asio_out::AsioStatus;

const NOW: i64 = 1_000_000_000;

fn facts() -> Facts {
    Facts {
        run_id: "r".to_string(),
        now_100ns: NOW,
        last_wire_stamp_100ns: NOW,
        receivers: 3,
        machine_name: Some("resolume-snv".to_string()),
        addresses: vec![Ipv4Addr::new(10, 77, 9, 201)],
        ..Facts::default()
    }
}

fn output(id: &str, kind: &'static str, state: &'static str) -> OutputStatus {
    OutputStatus {
        id: id.to_string(),
        kind,
        name: format!("name {id}"),
        enabled: true,
        state,
        reason: None,
        reason_code: None,
        rate: 48_000,
        format: "int24",
        channels: 2,
        delay_ms: 66.667,
        gain_db: -6.0,
        gain_limited_frames: 0,
        latency_ms: 66.7,
        min_delay_ms: Some(15.0),
        device_latency_ms: None,
        margin_us: None,
        blocks_sent: 0,
        blocks_dropped: 0,
        vban: None,
        note: None,
        asio: None,
        dante: None,
    }
}

fn with_card(o: OutputStatus, code: Option<&'static str>) -> OutputStatus {
    OutputStatus {
        asio: Some(AsioStatus {
            driver: "songplayer-snv".to_string(),
            reason_code: code,
            ..AsioStatus::default()
        }),
        ..o
    }
}

#[test]
fn a_node_with_nothing_wrong_is_ok_on_and_never_switchable() {
    let s = status(facts());
    assert_eq!((s.health, s.problems.len()), (Health::Ok, 0));
    let json = serde_json::to_string(&s).unwrap();
    assert_eq!(
        json,
        format!(
            concat!(
                r#"{{"app":"songplayer","version":"{}","run_id":"r","contract":2,"health":"ok","#,
                r#""problems":[],"machine":{{"name":"resolume-snv","addresses":["10.77.9.201"]}},"#,
                r#""state":"on","switchable":false,"links":[{{"id":"ndi-sp-program","#,
                r#""to":"SP-program","kind":"ndi","direction":"down","health":"ok","problems":[],"#,
                r#""detail":"prijímače: 3"}}]}}"#
            ),
            sp_core::config::VERSION
        )
    );
}

#[test]
fn no_frame_on_the_wire_for_five_seconds_is_bad() {
    let at = |last| {
        status(Facts {
            last_wire_stamp_100ns: last,
            degraded_reason: Some(PROGRAM_NO_RECEIVER_REASON),
            ..facts()
        })
    };
    assert_eq!(at(NOW - OUTPUT_STALE_100NS).health, Health::Warn);
    for dead in [NOW - OUTPUT_STALE_100NS - 1, 0] {
        let s = at(dead);
        assert_eq!(s.health, Health::Bad);
        assert_eq!(s.problems, [NO_OUTPUT], "said once, no receiver is no news");
        assert_eq!(s.links[0].health, Health::Bad);
    }
    assert_eq!(OUTPUT_STALE_100NS, 50_000_000);
    // Nothing yet is not a stamp near the epoch.
    let early = status(Facts {
        now_100ns: 1,
        last_wire_stamp_100ns: 0,
        ..facts()
    });
    assert_eq!(early.health, Health::Bad);
}

#[test]
fn each_other_trouble_is_a_warn_in_slovak() {
    let gpu = |state, error: Option<&str>| GpuClocksStatus {
        enabled: true,
        state,
        error: error.map(str::to_string),
        ..GpuClocksStatus::default()
    };
    let cases: Vec<(Facts, &str)> = vec![
        (
            Facts {
                degraded_reason: Some(PROGRAM_NO_RECEIVER_REASON),
                ..facts()
            },
            "NDI SP-program nikto neprijíma",
        ),
        (
            Facts {
                degraded_reason: Some(NOT_DISCOVERABLE_REASON),
                ..facts()
            },
            "NDI SP-program nie je v sieti viditeľné",
        ),
        (
            Facts {
                degraded_reason: Some(ON_DANTE_REASON),
                ..facts()
            },
            "NDI SP-program sa ohlasuje v sieti Dante",
        ),
        (
            Facts {
                outputs_problems: vec!["entry 1: x".to_string()],
                ..facts()
            },
            "Uložený zvukový výstup sa nedá prečítať: entry 1: x",
        ),
        (
            Facts {
                environment: vec!["Defender beží".to_string()],
                ..facts()
            },
            "Prostredie: Defender beží",
        ),
        (
            Facts {
                gpu_clocks: gpu(GpuClocksState::Refused, Some("no right")),
                ..facts()
            },
            "Grafická karta: takty sa nedajú držať (no right)",
        ),
        (
            Facts {
                gpu_clocks: gpu(GpuClocksState::Throttled, Some("heat")),
                ..facts()
            },
            "Grafická karta: karta spomaľuje sama (heat)",
        ),
        (
            Facts {
                gpu_clocks: gpu(GpuClocksState::Held, None),
                gpu_hung: Some("a call hangs".to_string()),
                ..facts()
            },
            "Grafická karta: ovládač neodpovedá (a call hangs)",
        ),
    ];
    for (facts, problem) in cases {
        let s = status(facts);
        assert_eq!(
            (s.health, s.problems),
            (Health::Warn, vec![problem.to_string()])
        );
    }
}

#[test]
fn clocks_held_partly_moved_or_absent_are_no_problem() {
    for state in [
        GpuClocksState::Off,
        GpuClocksState::Idle,
        GpuClocksState::Held,
        GpuClocksState::HeldPartly,
        GpuClocksState::Moved,
        GpuClocksState::NoNvidia,
    ] {
        let s = status(Facts {
            gpu_clocks: GpuClocksStatus {
                state,
                error: Some("x".to_string()),
                ..GpuClocksStatus::default()
            },
            ..facts()
        });
        assert_eq!(s.health, Health::Ok, "{state:?}");
    }
}

#[test]
fn an_enabled_output_that_waits_is_a_warn_and_names_why() {
    let vban = OutputStatus {
        reason_code: Some("unresolved"),
        ..output("out-1", "vban", STATE_WAITING)
    };
    let plain = OutputStatus {
        reason: Some("cannot build".to_string()),
        ..output("out-5", "asio", STATE_WAITING)
    };
    let s = status(Facts {
        outputs: vec![
            vban,
            with_card(output("out-2", "asio", STATE_WAITING), Some("busy")),
            with_card(output("out-3", "dante", STATE_WAITING), Some("no_clock")),
            plain,
            output("out-6", "vban", STATE_WAITING),
            output("out-7", "vban", "opening"),
            OutputStatus {
                enabled: false,
                ..output("out-8", "vban", STATE_WAITING)
            },
        ],
        ..facts()
    });
    assert_eq!(s.health, Health::Warn);
    let dante = format!(
        "Zvukový výstup name out-3 (out-3): {}",
        dante_reason_sk("no_clock")
    );
    assert_ne!(dante_reason_sk("no_clock"), asio_reason_sk("no_clock"));
    assert_eq!(
        s.problems,
        [
            "Zvukový výstup name out-1 (out-1): cieľ sa nedá preložiť na adresu",
            "Zvukový výstup name out-2 (out-2): ovládač používa iný program",
            dante.as_str(),
            "Zvukový výstup name out-5 (out-5): cannot build",
            "Zvukový výstup name out-6 (out-6): čaká",
        ]
    );
    let legs: Vec<(&str, Health)> = s.links.iter().map(|l| (l.id.as_str(), l.health)).collect();
    assert_eq!(
        legs,
        [
            ("ndi-sp-program", Health::Ok),
            ("out-1", Health::Warn),
            ("out-2", Health::Warn),
            ("out-3", Health::Warn),
            ("out-5", Health::Warn),
            ("out-6", Health::Warn),
            ("out-7", Health::Ok),
        ],
        "a switched-off output is no link"
    );
    assert_eq!(s.links[1].problems, [s.problems[0].clone()]);
}

/// #424: it runs, and no receiver finds it by its own name.
#[test]
fn a_dante_output_under_another_name_is_a_warn() {
    let named = |mdns_renamed: &[&str]| OutputStatus {
        dante: Some(DanteFigures {
            mdns_renamed: mdns_renamed.iter().map(|n| n.to_string()).collect(),
            ..DanteFigures::default()
        }),
        ..output("out-4", "dante", "running")
    };
    let of = |o| {
        status(Facts {
            outputs: vec![o],
            ..facts()
        })
    };
    let s = of(named(&["01@snv (2)._netaudio-chan._udp.local."]));
    assert_eq!((s.health, s.links[1].health), (Health::Warn, Health::Warn));
    assert_eq!(
        s.problems,
        [
            "Zvukový výstup name out-4 (out-4): v sieti Dante je ako „snv (2)“, jeho meno má iné zariadenie"
        ]
    );
    assert_eq!(of(named(&[])).health, Health::Ok);
}

#[test]
fn a_leg_names_where_it_leads_and_a_latency_only_when_measured() {
    let running = |kind| with_card(output("o", kind, STATE_RUNNING), None);
    let link = |o: OutputStatus| {
        let s = status(Facts {
            outputs: vec![o],
            ..facts()
        });
        s.links[1].clone()
    };
    let dante = link(running("dante"));
    assert_eq!(
        (dante.to.as_str(), dante.kind, dante.direction),
        ("songplayer-snv", "dante", "down")
    );
    assert_eq!(dante.latency_ms, Some(66.7));
    assert_eq!(dante.detail, "name o · running · zisk -6 dB");
    let unmeasured = OutputStatus {
        latency_ms: 0.0,
        ..running("asio")
    };
    assert_eq!(link(unmeasured).latency_ms, None);
    let waiting = OutputStatus {
        state: STATE_WAITING,
        ..running("asio")
    };
    assert_eq!(link(waiting).latency_ms, None);
    // Its figure is its set delay, never a leg's latency.
    let vban = link(output("o", "vban", STATE_RUNNING));
    assert_eq!((vban.latency_ms, vban.to.as_str()), (None, "name o"));
}

#[test]
fn the_addresses_are_the_lan_legs_and_the_dante_subnets_only() {
    let a = |o: [u8; 4]| Ipv4Addr::from(o);
    let lan = a([10, 77, 9, 201]);
    let ifaces = [
        (a([127, 0, 0, 1]), 8),
        (a([169, 254, 1, 2]), 16),
        (lan, 23),
        (a([10, 77, 8, 40]), 24), // a second address in the LAN's /23
        (a([10, 77, 7, 107]), 24),
        (a([100, 100, 1, 1]), 32), // Tailscale
        (a([172, 20, 0, 1]), 20),  // a virtual switch
        (lan, 23),
    ];
    let dante = [Cidr::parse("10.77.7.0/24").unwrap()];
    assert_eq!(
        rig_addresses(&ifaces, Some(lan), &dante),
        [a([10, 77, 7, 107]), a([10, 77, 8, 40]), lan]
    );
    assert_eq!(
        rig_addresses(&ifaces, Some(lan), &[]),
        [a([10, 77, 8, 40]), lan]
    );
    assert_eq!(rig_addresses(&ifaces, None, &dante), [a([10, 77, 7, 107])]);
    // A wide Dante range never brings a loopback or link-local one in.
    let all = [Cidr::parse("0.0.0.0/0").unwrap()];
    assert_eq!(
        rig_addresses(&ifaces[..2], None, &all),
        Vec::<Ipv4Addr>::new()
    );
}

/// A healthy row of playlist `id`.
pub(crate) fn row(id: i64) -> PipelineHealthSnapshot {
    PipelineHealthSnapshot {
        playlist_id: id,
        ndi_name: format!("SP-{id}"),
        ..crate::playback::ndi_health::lock_state_tests::sample_snapshot()
    }
}

#[test]
fn a_source_on_program_that_cannot_play_is_a_problem() {
    let failed = |count| {
        let mut r = row(7);
        r.open_failures = Some(sp_core::playback::OpenFailures {
            count,
            last_error: "x".to_string(),
            retry_at_ms: None,
            retry_in_ms: None,
            on_program: true,
        });
        r
    };
    let mut slow = row(7);
    slow.degraded_reason = Some("no frames in 10s".to_string());
    let of = |source, row: &PipelineHealthSnapshot| source_problem(source, Some(row), false);
    assert_eq!(of(Some(7), &row(7)), None);
    assert_eq!(
        of(Some(7), &failed(2)),
        None,
        "the next one is tried at once"
    );
    assert_eq!(
        of(Some(7), &failed(3)).as_deref(),
        Some("Playlist na programe (SP-7) nehrá: neotvorených videí po sebe: 3")
    );
    assert_eq!(
        of(Some(7), &slow).as_deref(),
        Some("Playlist na programe (SP-7) nedodáva obraz: no frames in 10s")
    );
    assert_eq!(of(Some(8), &slow), None, "another playlist's row");
    assert_eq!(of(None, &slow), None, "nothing on program");
    assert_eq!(source_problem(Some(7), None, false), None);

    let obs = "Na programe je OBS manuál a jeho NDI vstup nie je pripojený";
    assert_eq!(source_problem(Some(-1), None, false).as_deref(), Some(obs));
    assert_eq!(source_problem(Some(-1), None, true), None);

    let s = status(Facts {
        source_problem: Some(obs.to_string()),
        ..facts()
    });
    assert_eq!(
        (s.health, s.problems),
        (Health::Warn, vec![obs.to_string()])
    );
}

#[test]
fn an_unnamed_pc_is_a_problem_and_carries_no_machine() {
    let s = status(Facts {
        machine_name: None,
        ..facts()
    });
    assert_eq!((s.health, s.machine), (Health::Warn, None));
}
