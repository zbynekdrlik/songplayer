use super::*;

const MS: Duration = Duration::from_millis(1);
/// 60 Hz.
const P: Duration = Duration::from_nanos(16_666_667);

/// Arrivals `2 · P` apart from `from` on, each told as the 2 ms around it.
fn arrivals(from: Instant, n: u32) -> Vec<Arrival> {
    let one = |i| Arrival {
        at: from + P * 2 * i + MS,
        late: 2 * MS,
    };
    (0..n).map(one).collect()
}

fn display(at: Instant) -> Option<VblankGrid> {
    Some(VblankGrid {
        at,
        period: 16 * MS,
    })
}

/// A clock with Arena's grid: 26 arrivals from `t0` on.
fn heard_clock(t0: Instant) -> ArenaClock {
    let clock = ArenaClock::default();
    clock.heard(&arrivals(t0, 26));
    clock
}

fn off_line(grid: VblankGrid, line: Instant) -> Duration {
    let since = if grid.at > line {
        grid.at - line
    } else {
        line - grid.at
    };
    let past = since.as_nanos() % grid.period.as_nanos();
    let past = Duration::from_nanos(past as u64);
    past.min(grid.period - past)
}

#[test]
fn arenas_grid_wins_an_offset_before_its_arrivals() {
    let t0 = Instant::now() + Duration::from_secs(100);
    let clock = heard_clock(t0);
    let now = t0 + P * 52;
    let grid = clock.choose(display(t0), now).expect("a grid");
    assert_eq!(grid.period, P);
    let origin = t0 - Duration::from_micros(12_200);
    assert!(off_line(grid, origin) < Duration::from_micros(100));
    assert!(clock.set_offset_us(Some(9_000)));
    assert!(!clock.set_offset_us(Some(9_000)), "the same is no change");
    let grid = clock.choose(display(t0), now).expect("a grid");
    assert!(off_line(grid, t0 - 9 * MS) < Duration::from_micros(100));
    assert_eq!(clock.status(now).offset_us, Some(9_000));
}

/// `off`: the way back, live, for the wall's on/off comparison. What the
/// sends then are to Arena's pictures is still measured.
#[test]
fn off_gives_the_pacing_back_to_the_display() {
    let t0 = Instant::now() + Duration::from_secs(100);
    let clock = heard_clock(t0);
    let now = t0 + P * 52;
    assert_ne!(clock.choose(display(t0), now), display(t0));
    assert!(clock.set_offset_us(None));
    assert!(!clock.set_offset_us(None), "the same is no change");
    assert_eq!(clock.choose(display(t0), now), display(t0));
    assert_eq!(clock.choose(None, now), None);
    let next = arrivals(now, 13);
    clock.sent(next[0].at - 3 * MS);
    clock.heard(&next);
    let status = clock.status(now);
    assert_eq!((status.grid, status.offset_us), ("none", None));
    assert_eq!(status.engine, "ok", "still asked");
    assert_eq!(status.send_to_arrival_us_p50, 2_000);
    assert!(clock.set_offset_us(Some(12_200)));
    assert_ne!(clock.choose(display(t0), now), display(t0));
}

/// Usable to its last instant.
#[test]
fn a_grid_that_ran_out_gives_way_to_the_display_or_to_nothing() {
    let t0 = Instant::now() + Duration::from_secs(100);
    let clock = heard_clock(t0);
    let until = clock.shared().published.unwrap().until;
    assert_ne!(clock.choose(display(t0), until), display(t0));
    assert_eq!(clock.status(until).grid, "arena");
    let after = until + Duration::from_nanos(1);
    assert_eq!(clock.choose(display(t0), after), display(t0));
    assert_eq!(clock.status(after).grid, "display");
    assert_eq!(clock.choose(None, after), None);
    assert_eq!(clock.status(after).grid, "none");
    // Only Arena's own comings and goings count.
    assert_eq!(clock.status(after).source_changes, 1);
}

/// PP: no engine at all, the display as before and no change counted.
#[test]
fn without_an_engine_the_display_paces_and_nothing_changes() {
    let t0 = Instant::now();
    let clock = ArenaClock::default();
    assert_eq!(clock.status(t0).engine, "not_asked");
    assert_eq!(clock.status(t0).grid, "none");
    for i in 0..5 {
        clock.silent(Engine::Unreachable);
        assert_eq!(clock.choose(display(t0), t0 + P * i), display(t0));
    }
    assert_eq!(
        clock.status(t0),
        ArenaStatus {
            grid: "display",
            engine: "unreachable",
            offset_us: Some(12_200),
            arrival_age_ms: None,
            period_ns: 0,
            send_to_arrival_us_p1: 0,
            send_to_arrival_us_p50: 0,
            send_to_arrival_us_p99: 0,
            steps: 0,
            source_changes: 0,
        }
    );
}

#[test]
fn each_answer_has_its_word() {
    let words = [
        (Engine::NotAsked, "not_asked"),
        (Engine::Ok, "ok"),
        (Engine::Unreachable, "unreachable"),
        (Engine::Old, "old"),
        (Engine::OtherSender, "other_sender"),
        (Engine::BadAnswer, "bad_answer"),
    ];
    for (engine, word) in words {
        assert_eq!(engine.as_str(), word);
    }
}

#[test]
fn the_send_before_an_arrival_modulo_the_refresh() {
    let t0 = Instant::now();
    let sends: VecDeque<Instant> = [t0, t0 + 33 * MS, t0 + 66 * MS].into();
    let us = |ms| send_to_arrival_us(&sends, t0 + ms * MS, 16 * MS);
    assert_eq!(us(43), Some(10_000));
    assert_eq!(us(33), Some(0), "the send itself");
    assert_eq!(us(90), Some(8_000), "24 ms after the last");
    let before = t0.checked_sub(MS);
    assert_eq!(
        before.and_then(|t| send_to_arrival_us(&sends, t, 16 * MS)),
        None
    );
}

#[test]
fn the_distance_is_of_the_sends_on_this_grid_and_offset() {
    let t0 = Instant::now() + Duration::from_secs(100);
    let clock = heard_clock(t0);
    let status = clock.status(t0 + P * 50 + 71 * MS);
    assert_eq!(status.arrival_age_ms, Some(70));
    assert_eq!((status.engine, status.period_ns), ("ok", 0));
    assert_eq!(status.send_to_arrival_us_p50, 0, "nothing was sent");

    let round = |clock: &ArenaClock, from: Instant, early: Duration| {
        clock.choose(None, from);
        let next = arrivals(from, 13);
        for arrival in &next {
            clock.sent(arrival.at - MS - early);
        }
        clock.heard(&next);
        clock.status(from)
    };
    let status = round(&clock, t0 + P * 52, 10 * MS);
    assert_eq!(
        (
            status.send_to_arrival_us_p1,
            status.send_to_arrival_us_p50,
            status.send_to_arrival_us_p99
        ),
        (10_000, 10_000, 10_000)
    );
    // The same grid and offset add up: 13 of each.
    let status = round(&clock, t0 + P * 78, 6 * MS);
    assert_eq!(status.send_to_arrival_us_p1, 6_000);
    assert_eq!(status.send_to_arrival_us_p99, 10_000);
    // Another offset starts anew, its old sends forgotten.
    assert!(clock.set_offset_us(Some(9_000)));
    assert!(clock.shared().sends.is_empty());
    let status = round(&clock, t0 + P * 104, 7 * MS);
    assert_eq!(status.send_to_arrival_us_p1, 7_000);
    assert_eq!(status.send_to_arrival_us_p99, 7_000);
    // So does another source.
    clock.choose(display(t0), t0 + Duration::from_secs(60));
    assert!(clock.shared().sends.is_empty());
}

#[test]
fn known_arrivals_are_measured_once() {
    let t0 = Instant::now() + Duration::from_secs(100);
    let clock = ArenaClock::default();
    clock.sent(t0 - MS);
    let first = arrivals(t0, 5);
    clock.heard(&first);
    clock.heard(&first);
    // From the engine's pause: too wide a window to measure with. One just
    // narrower counts at its middle.
    let one = |ms, late_us| {
        clock.heard(&[Arrival {
            at: t0 + ms * MS,
            late: Duration::from_micros(late_us),
        }]);
    };
    one(300, 3_500);
    assert_eq!(clock.measured().distances.0.len(), 5);
    clock.sent(t0 + 310 * MS);
    one(320, 3_000);
    assert_eq!(clock.measured().distances.0.back(), Some(&8_500));
    clock.measured().distances.0.pop_back();
    assert_eq!(clock.measured().distances.0.len(), 5);
}

#[test]
fn the_last_256_sends_are_kept() {
    let t0 = Instant::now();
    let clock = ArenaClock::default();
    for i in 0..300 {
        clock.sent(t0 + MS * i);
    }
    let shared = clock.shared();
    assert_eq!(shared.sends.len(), 256);
    assert_eq!(shared.sends.front(), Some(&(t0 + 44 * MS)));
}

/// The poll measures while the boundaries go on: neither holds the other's
/// lock (a poll that held it would hang here).
#[test]
fn choosing_waits_for_no_measurement() {
    let t0 = Instant::now() + Duration::from_secs(100);
    let clock = heard_clock(t0);
    let _fitting = clock.measured();
    assert!(clock.choose(None, t0 + P * 52).is_some());
    clock.sent(t0);
    assert!(clock.set_offset_us(Some(1)));
}

#[test]
fn a_change_of_source_logs_one_line() {
    let captured = crate::test_log::Captured::default();
    let t0 = Instant::now() + Duration::from_secs(100);
    tracing::subscriber::with_default(crate::test_log::capturing(&captured), || {
        let clock = ArenaClock::default();
        clock.choose(display(t0), t0);
        clock.heard(&arrivals(t0, 26));
        for i in 0..5 {
            clock.choose(display(t0), t0 + P * i);
        }
    });
    let lines = captured.lines_with("the sends follow another grid");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("display") && lines[0].contains("arena"));
}

/// A PC without wall-bridge whose display comes and goes: as before #272.
#[test]
fn the_display_coming_and_going_is_no_change_of_source() {
    let captured = crate::test_log::Captured::default();
    let t0 = Instant::now() + Duration::from_secs(100);
    tracing::subscriber::with_default(crate::test_log::capturing(&captured), || {
        let clock = ArenaClock::default();
        for grid in [None, display(t0), None, display(t0)] {
            clock.silent(Engine::Unreachable);
            clock.choose(grid, t0);
        }
        assert_eq!(clock.status(t0).source_changes, 0);
        // Arena from here on, and back to nothing.
        clock.heard(&arrivals(t0, 26));
        clock.choose(display(t0), t0);
        clock.choose(None, t0 + Duration::from_secs(60));
        assert_eq!(clock.status(t0).source_changes, 2);
    });
    let lines = captured.lines_with("the sends follow another grid");
    assert_eq!(lines.len(), 2, "{lines:?}");
}

/// Each change of what the engine answers is one line, not one a poll; a PC
/// that never had an engine says nothing.
#[test]
fn a_change_of_the_engines_answer_logs_one_line() {
    let captured = crate::test_log::Captured::default();
    let t0 = Instant::now() + Duration::from_secs(100);
    let lines = || captured.lines_with("wall-bridge's engine answers otherwise");
    tracing::subscriber::with_default(crate::test_log::capturing(&captured), || {
        let clock = ArenaClock::default();
        for _ in 0..3 {
            clock.silent(Engine::Unreachable);
        }
        assert_eq!(lines(), Vec::<String>::new());
        clock.heard(&arrivals(t0, 1));
        clock.heard(&arrivals(t0, 2));
        assert_eq!(lines().len(), 1);
        assert!(lines()[0].contains("unreachable") && lines()[0].contains("ok"));
        let then = [
            Engine::Old,
            Engine::BadAnswer,
            Engine::OtherSender,
            Engine::Unreachable,
        ];
        for (i, engine) in then.into_iter().enumerate() {
            clock.silent(engine);
            clock.silent(engine);
            assert_eq!(lines().len(), i + 2);
            assert!(lines()[i + 1].contains(engine.as_str()));
        }
        // An old engine from the first answer on is told too.
        ArenaClock::default().silent(Engine::Old);
        assert_eq!(lines().len(), 6);
    });
}
