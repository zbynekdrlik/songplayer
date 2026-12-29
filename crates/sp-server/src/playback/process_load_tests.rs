//! #432: the CPU's use of a hold-up, on made-up answers of Windows.

use super::*;
use std::sync::mpsc::sync_channel;

const BASE: u64 = 0x1_0000;

/// `SystemProcessInformation` as Windows lays it out: each entry, then its
/// name, the next entry 8-byte aligned.
fn answer(processes: &[(u64, i64, &str, i64, i64)]) -> Vec<u8> {
    let mut buf: Vec<u8> = Vec::new();
    for (i, &(pid, created, name, user, kernel)) in processes.iter().enumerate() {
        let entry = buf.len();
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let size = (256 + name.len()).next_multiple_of(8);
        buf.resize(entry + size, 0);
        let mut put =
            |at: usize, b: &[u8]| buf[entry + at..entry + at + b.len()].copy_from_slice(b);
        let next = if i + 1 == processes.len() {
            0
        } else {
            size as u32
        };
        put(0, &next.to_le_bytes());
        put(32, &created.to_le_bytes());
        put(40, &user.to_le_bytes());
        put(48, &kernel.to_le_bytes());
        put(56, &(name.len() as u16).to_le_bytes());
        put(64, &(BASE + entry as u64 + 256).to_le_bytes());
        put(80, &pid.to_le_bytes());
        put(256, &name);
    }
    buf
}

fn process(pid: u64, created: i64, name: &str, user_ms: i64, kernel_ms: i64) -> Process {
    Process {
        pid,
        created,
        name: name.into(),
        user: user_ms * UNITS_PER_MS,
        kernel: kernel_ms * UNITS_PER_MS,
    }
}

fn sample(at_ms: u64) -> Sample {
    Sample {
        at: Duration::from_millis(at_ms),
        ..Sample::default()
    }
}

#[test]
fn a_boundary_is_a_hold_up_from_100_ms_on_by_either_figure() {
    let late = |ready_late_us, vban_feed_late_us| {
        held_up_us(&BoundarySample {
            ready_late_us,
            vban_feed_late_us,
            submit_us: 900_000,
        })
    };
    assert_eq!(late(99_999, 99_999), None);
    assert_eq!(late(100_000, 0), Some(100_000));
    // 20.12.2026 09:22:18, the first of the two.
    assert_eq!(late(216_254, 78_659), Some(216_254));
    assert_eq!(late(10, 235_000), Some(235_000));
}

/// Asked on every boundary, beside the late hand-off's WARN and its limit: a
/// boundary held 216 ms with its sound handed over in time wrote no line, and
/// a small lateness before it could use the limit up (review of 27.12.2026).
#[test]
fn a_hold_up_is_asked_for_once_and_again_when_a_longer_one_comes() {
    let mut hold_ups = HoldUps::default();
    let mut asks = |at_ms: i64, ready_late_ms: u64| {
        let sample = BoundarySample {
            ready_late_us: ready_late_ms * 1_000,
            vban_feed_late_us: 60_000,
            submit_us: 0,
        };
        hold_ups.observe(at_ms * 10_000, &sample)
    };
    assert_eq!(asks(0, 70), None);
    assert_eq!(asks(1_000, 216), Some(216_000));
    // Its backlog is served late too: the same hold-up.
    assert_eq!(asks(1_033, 183), None);
    assert_eq!(asks(1_066, 216), None);
    // A longer one is another.
    assert_eq!(asks(3_000, 235), Some(235_000));
    assert_eq!(asks(7_999, 235), None);
    assert_eq!(asks(8_000, 120), Some(120_000));
}

/// #432, resolume-pp, 29.12.2026: every CPU taken for 400 ms, 251 Dante blocks
/// short, and no line: the late boundaries were dropped, the next was on time.
#[test]
fn a_stand_of_the_senders_thread_is_a_hold_up_without_a_late_boundary() {
    let ms = Duration::from_millis;
    let mut hold_ups = HoldUps::default();
    assert_eq!(hold_ups.stood(0, ms(99)), None);
    assert_eq!(hold_ups.stood(0, ms(328)), Some(328_000));
    // The same hold-up, by the boundary it left waiting; one limit for both.
    let sample = BoundarySample {
        ready_late_us: 300_000,
        vban_feed_late_us: 0,
        submit_us: 0,
    };
    assert_eq!(hold_ups.observe(330_000, &sample), None);
    assert_eq!(hold_ups.stood(50_000_000, ms(100)), Some(100_000));
}

#[test]
fn every_process_but_the_idle_one_is_read_with_its_name() {
    let buf = answer(&[
        (0, 0, "", 0, 999),
        (4, 1, "System", 0, 70),
        (4321, 5, "Arena.exe", 30, 12),
    ]);
    let found = parse_processes(&buf, BASE);
    let plain: Vec<_> = found
        .iter()
        .map(|p| (p.pid, p.created, p.name.as_str(), p.user, p.kernel))
        .collect();
    assert_eq!(
        plain,
        [(4, 1, "System", 0, 70), (4321, 5, "Arena.exe", 30, 12)]
    );
}

#[test]
fn a_cut_answer_or_a_name_outside_it_ends_nothing() {
    let buf = answer(&[(4, 1, "System", 1, 2), (8, 1, "b.exe", 3, 4)]);
    assert_eq!(parse_processes(&[], BASE), []);
    // The second entry is cut in its fixed part.
    assert_eq!(parse_processes(&buf[..300], BASE).len(), 1);
    // The name's address lies before the buffer.
    let found = parse_processes(&buf, BASE * 2);
    assert_eq!((found.len(), found[0].name.as_str()), (2, ""));
}

#[test]
fn a_core_is_48_bytes_of_five_times() {
    let mut buf = Vec::new();
    for v in [10i64, 20, 30, 4, 5, 77, 11, 21, 31, 6, 7, 88] {
        buf.extend(v.to_le_bytes());
    }
    let core = |idle, kernel, user, dpc, interrupt| Core {
        idle,
        kernel,
        user,
        dpc,
        interrupt,
    };
    assert_eq!(
        parse_cores(&buf),
        [core(10, 20, 30, 4, 5), core(11, 21, 31, 6, 7)]
    );
}

#[test]
fn the_sample_is_the_newest_from_before_the_boundary_was_due() {
    let kept = [sample(1_000), sample(2_000), sample(3_000)];
    let at = |now, late| {
        before_hold_up(
            &kept,
            Duration::from_millis(now),
            Duration::from_millis(late),
        )
        .map(|s| s.at.as_millis())
    };
    assert_eq!(at(3_300, 200), Some(3_000));
    assert_eq!(at(3_200, 200), Some(3_000));
    // The last one was taken inside the hold-up: it would hide its start.
    assert_eq!(at(3_199, 200), Some(2_000));
    assert_eq!(at(3_100, 2_500), None);
}

#[test]
fn the_load_is_the_difference_and_the_busiest_comes_first() {
    let mut before = sample(1_000);
    before.processes = vec![
        process(4, 1, "System", 0, 500),
        process(10, 1, "Arena.exe", 1_000, 200),
        process(11, 1, "quiet.exe", 50, 50),
        process(12, 1, "old.exe", 900, 900),
    ];
    // Since the PC's start, a different past on each core.
    let past = [
        Core {
            idle: 7_000,
            kernel: 9_000,
            user: 3_000,
            dpc: 400,
            interrupt: 300,
        },
        Core {
            idle: 5_000,
            kernel: 6_000,
            user: 2_000,
            dpc: 900,
            interrupt: 100,
        },
    ];
    before.cores = past.to_vec();
    let mut after = sample(1_250);
    after.processes = vec![
        process(4, 1, "System", 0, 540),
        process(10, 1, "Arena.exe", 1_100, 230),
        process(11, 1, "quiet.exe", 50, 50),
        // The pid came again: a new process, all of its time is new.
        process(12, 7, "new.exe", 5, 30),
    ];
    let since = |c: Core, idle, kernel, user, dpc, interrupt| Core {
        idle: c.idle + idle,
        kernel: c.kernel + kernel,
        user: c.user + user,
        dpc: c.dpc + dpc,
        interrupt: c.interrupt + interrupt,
    };
    after.cores = vec![
        since(past[0], 50, 150, 100, 75, 10),
        since(past[1], 200, 200, 50, 0, 25),
    ];
    let load = Load::between(&before, &after);
    assert_eq!(load.span_ms, 250);
    assert_eq!(load.busy_pct, 50.0);
    assert_eq!(load.worst_dpc_pct, 30.0);
    assert_eq!(load.worst_interrupt_pct, 10.0);
    assert_eq!(
        load.named(),
        "Arena.exe(10) 100+30 ms, System(4) 0+40 ms, new.exe(12) 5+30 ms"
    );
}

/// A process that ended before the reading is in no list of Windows: the time
/// nobody in the line used says so, with the names of those that are gone.
#[test]
fn the_time_of_processes_that_ended_is_told() {
    let core = |idle_ms: i64, kernel_ms: i64, user_ms: i64| Core {
        idle: idle_ms * UNITS_PER_MS,
        kernel: kernel_ms * UNITS_PER_MS,
        user: user_ms * UNITS_PER_MS,
        ..Core::default()
    };
    let mut before = sample(1_000);
    before.cores = vec![core(5, 9, 3), core(5, 9, 3)];
    before.processes = vec![
        process(10, 1, "Arena.exe", 1_000, 200),
        process(12, 1, "old.exe", 900, 900),
        process(13, 1, "ffmpeg.exe", 3, 4),
    ];
    let mut after = sample(1_250);
    // 200 + 180 ms busy.
    after.cores = vec![core(55, 109, 153), core(75, 109, 153)];
    after.processes = vec![
        process(10, 1, "Arena.exe", 1_100, 230),
        process(12, 7, "new.exe", 5, 5),
    ];
    let load = Load::between(&before, &after);
    assert_eq!(load.unnamed_ms, 240);
    assert_eq!(load.ended, ["old.exe", "ffmpeg.exe"]);
    // The cores' and the processes' times are not read at one instant.
    after.processes[0].user += 900 * UNITS_PER_MS;
    assert_eq!(Load::between(&before, &after).unnamed_ms, 0);
}

#[test]
fn no_core_time_is_no_load_and_the_line_names_eight() {
    let mut after = sample(1);
    after.processes = (1..=9).map(|n| process(n, 1, "p", n as i64, 0)).collect();
    let load = Load::between(&sample(0), &after);
    assert_eq!((load.busy_pct, load.worst_dpc_pct), (0.0, 0.0));
    assert_eq!(load.used.len(), 9);
    assert_eq!(load.named().matches("ms").count(), 8);
    assert!(!load.named().contains("p(1)"));
}

/// The loop on a clock of its own: 6 samples 1 s apart by timeout, then the
/// hold-up asked for from inside the reading.
#[test]
fn the_loop_answers_a_hold_up_from_the_samples_it_kept() {
    for (late_us, span) in [
        (100_000, Some(1_000)),
        (3_500_000, Some(4_000)),
        (4_500_000, None),
    ] {
        let (ask, asked) = sync_channel(1);
        let mut ask = Some(ask);
        let mut readings = 0u64;
        let mut answers = Vec::new();
        run(
            &asked,
            Duration::from_millis(1),
            || {
                readings += 1;
                match readings {
                    2 => return None,
                    6 => ask.as_ref().unwrap().send(late_us).unwrap(),
                    7 => ask = None,
                    _ => {}
                }
                Some(sample(readings * 1_000))
            },
            |a| answers.push((a.late_us, a.load.map(|l| l.span_ms))),
        );
        assert_eq!(answers, [(late_us, span)]);
        assert_eq!(readings, 7);
    }
}
