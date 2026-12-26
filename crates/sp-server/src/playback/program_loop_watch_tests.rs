//! #425: the watch over the sender's loop.

use super::*;

const SECOND: i64 = 10_000_000;

#[test]
fn a_step_is_slow_past_50_ms_and_named() {
    let mut watch = LoopWatch::default();
    assert_eq!(watch.observe(Step::Serve, SLOW, 0), None);
    let took = SLOW + Duration::from_micros(1);
    let expected = SlowStep {
        step: Step::Serve,
        took,
        suppressed: 0,
    };
    assert_eq!(watch.observe(Step::Serve, took, 0), Some(expected));
}

#[test]
fn each_step_has_one_line_in_ten_seconds_of_its_own() {
    let mut watch = LoopWatch::default();
    let took = Duration::from_millis(700);
    let steps = [
        Step::Follow,
        Step::Take,
        Step::Serve,
        Step::Rest,
        Step::Receivers,
    ];
    for step in steps {
        assert!(watch.observe(step, took, 0).is_some(), "{step:?}");
    }
    for step in steps {
        assert_eq!(watch.observe(step, took, 10 * SECOND - 1), None, "{step:?}");
        let again = watch.observe(step, took, 10 * SECOND).unwrap();
        assert_eq!((again.step, again.suppressed), (step, 1));
    }
}

/// What a step was timed for is not told again as the rest, and the next
/// pass starts from nothing.
#[test]
fn the_rest_of_a_pass_is_what_no_step_was_timed_for() {
    let cap = crate::test_log::Captured::default();
    let hour = Duration::from_secs(3600);
    tracing::subscriber::with_default(crate::test_log::capturing(&cap), || {
        let mut watch = LoopWatch {
            timed: hour,
            ..LoopWatch::default()
        };
        watch.end_pass(hour + SLOW, 0);
        assert_eq!(cap.lines_with("stood still").len(), 0);
        watch.time(Step::Take, hour, 0, || {
            std::thread::sleep(Duration::from_millis(2));
        });
        assert!(watch.timed >= Duration::from_millis(2), "{watch:?}");
        watch.timed = Duration::ZERO;
        watch.end_pass(SLOW, 0);
        watch.end_pass(SLOW + SLOW, 0);
    });
    let lines = cap.lines_with("stood still");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("step=Rest took_ms=100"), "{lines:?}");
}

#[test]
fn a_timed_step_is_logged_only_past_the_wait_it_asked_for() {
    let cap = crate::test_log::Captured::default();
    let slept = Duration::from_millis(60);
    tracing::subscriber::with_default(crate::test_log::capturing(&cap), || {
        let mut watch = LoopWatch::default();
        // An hour asked: nothing a loaded computer does makes this one slow.
        let hour = Duration::from_secs(3600);
        assert_eq!(watch.time(Step::Take, hour, 0, || 7), 7);
        watch.time(Step::Receivers, Duration::ZERO, 0, || {
            std::thread::sleep(slept);
        });
    });
    let lines = cap.lines_with("stood still");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("step=Receivers"), "{lines:?}");
}

/// The line of a slow boundary says which call of the NDI library held it,
/// and what of it was SongPlayer's own; it is told once, not as the rest too.
#[test]
fn a_slow_boundary_names_the_library_s_calls() {
    let cap = crate::test_log::Captured::default();
    let ms = Duration::from_millis;
    tracing::subscriber::with_default(crate::test_log::capturing(&cap), || {
        let mut watch = LoopWatch::default();
        let calls = |audio, video| NdiCalls {
            audio: ms(audio),
            video: ms(video),
        };
        watch.served(SLOW, calls(20, 25), 0);
        watch.served(ms(2504), calls(3, 2490), 0);
        watch.end_pass(SLOW + ms(2504), 0);
    });
    let lines = cap.lines_with("stood still");
    assert_eq!(lines.len(), 1, "{lines:?}");
    for part in [
        "step=Serve",
        "took_ms=2504",
        "ndi_audio_ms=3",
        "ndi_video_ms=2490",
        "own_ms=11",
    ] {
        assert!(lines[0].contains(part), "{part} in {lines:?}");
    }
}
