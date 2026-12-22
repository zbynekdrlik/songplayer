//! #317: when a lost helper starts again, and what is a line of it. The
//! helper as a real process: `process_tests.rs`.

use super::*;

const S: Duration = Duration::from_secs(1);

#[test]
fn a_lost_helper_starts_again_after_seconds_then_ever_less_often() {
    assert_eq!(RESTART_FIRST, 5 * S);
    let t0 = Instant::now();
    let mut backoff = Backoff::new(RESTART_FIRST);
    assert!(backoff.due(t0), "the first start waits for nothing");
    let waits: Vec<u64> = (0..12).map(|_| backoff.lost(t0, 2 * S).as_secs()).collect();
    assert_eq!(
        waits,
        [5, 10, 20, 40, 80, 160, 320, 640, 1280, 2560, 3600, 3600]
    );
    assert!(!backoff.due(t0 + 3599 * S));
    assert!(backoff.due(t0 + 3600 * S));
}

#[test]
fn a_helper_that_ran_ten_minutes_or_a_new_switch_starts_the_wait_over() {
    let t0 = Instant::now();
    let mut backoff = Backoff::new(RESTART_FIRST);
    backoff.lost(t0, Duration::ZERO);
    assert_eq!(backoff.lost(t0, SETTLED - S), 10 * S);
    assert_eq!(backoff.lost(t0, SETTLED), 5 * S);
    assert_eq!(backoff.lost(t0, Duration::ZERO), 10 * S);
    backoff.reset();
    assert!(backoff.due(t0));
    assert_eq!(backoff.lost(t0, Duration::ZERO), 5 * S);
}

/// The reader passes replies on, ends at the first line that is none, and
/// never takes in a line without end.
#[test]
fn the_reader_ends_at_the_first_line_that_is_no_reply() {
    let reply = Reply {
        status: GpuClocksStatus::default(),
        owed: true,
        events: Vec::new(),
    };
    let line = serde_json::to_string(&reply).unwrap();
    let read = |text: String| {
        let (say, said) = channel();
        read_replies(std::io::Cursor::new(text), &say);
        drop(say);
        said.iter().collect::<Vec<_>>()
    };
    assert_eq!(
        read(format!("{line}\n{line}\n")),
        [Ok(reply.clone()), Ok(reply.clone())]
    );
    assert_eq!(
        read(format!("{line}\nnvml says hello\n{line}\n")),
        [Ok(reply), Err("\"nvml says hello\\n\"".to_string())]
    );
    let endless = read("x".repeat(200_000));
    assert_eq!(endless, [Err(format!("{:?}", "x".repeat(80)))]);
}
