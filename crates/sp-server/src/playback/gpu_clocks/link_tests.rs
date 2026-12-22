//! #317: when a lost helper starts again, and what is a line of it. The
//! helper as a real process: `process_tests.rs`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::test_log::{Captured, capturing};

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

/// A helper's stdin that takes everything, and a stdout that says nothing
/// and ends with it.
struct Input(Sender<()>);
struct Output(Receiver<()>);

impl Write for Input {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = self.0.send(());
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Read for Output {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        while self.0.recv().is_ok() {}
        Ok(0)
    }
}

/// A process that ends after being asked so many times (`None` = never).
#[derive(Clone, Default)]
struct Scripted {
    ends_in: Option<u32>,
    /// `ends_in` once it is killed.
    killed_ends_in: Option<u32>,
    dirty: bool,
    /// Ends it whatever else is set.
    released: Arc<AtomicBool>,
}

impl Process for Scripted {
    fn exited(&mut self) -> Option<Exit> {
        if self.ends_in != Some(0) && !self.released.load(Ordering::Relaxed) {
            self.ends_in = self.ends_in.map(|left| left - 1);
            return None;
        }
        Some(Exit {
            clean: !self.dirty,
            code: "code 7".to_string(),
        })
    }
    fn kill(&mut self) {
        self.ends_in = self.killed_ends_in;
    }
}

type Launches = Arc<Mutex<Vec<bool>>>;
type Launch = Box<dyn FnMut(bool) -> Result<Started, String>>;

/// A supervisor whose helpers are all `process`, silent (`mute`) or with
/// their stdout closed at once; and the `owed` of every start.
fn scripted(process: Scripted, mute: bool, hung_after: Duration) -> (Supervisor<Launch>, Launches) {
    let launches = Launches::default();
    let told = launches.clone();
    let launch: Launch = Box::new(move |owed| {
        told.lock().unwrap().push(owed);
        let (input, output) = channel();
        Ok(Started {
            input: Box::new(Input(input)),
            output: if mute {
                Box::new(Output(output))
            } else {
                Box::new(std::io::empty())
            },
            process: Box::new(process.clone()),
        })
    });
    let store: &'static GpuClocksStore = Box::leak(Box::default());
    let supervisor = Supervisor::new(launch, store, hung_after, Duration::ZERO);
    (supervisor, launches)
}

const ON: Inputs = Inputs {
    enabled: true,
    playing: true,
};
const OFF: Inputs = Inputs {
    enabled: false,
    playing: true,
};
const NEVER: Duration = Duration::from_secs(3600);

/// It may have fixed the clocks before its first word.
#[test]
fn a_helper_that_died_without_a_word_owes_the_clocks() {
    let process = Scripted {
        ends_in: Some(0),
        ..Scripted::default()
    };
    let (mut supervisor, launches) = scripted(process, true, NEVER);
    supervisor.step(ON);
    supervisor.step(OFF);
    assert_eq!(*launches.lock().unwrap(), [false, true]);
}

/// A dying process closes its stdout before its exit code is there.
#[test]
fn the_exit_code_of_a_dying_helper_is_waited_for() {
    let process = Scripted {
        ends_in: Some(40),
        ..Scripted::default()
    };
    let (mut supervisor, _) = scripted(process, false, NEVER);
    supervisor.step(ON);
    // Bounded: its closed stdout is heard within a few of these.
    for _ in 0..5_000 {
        if supervisor.store.current().error.is_some() {
            break;
        }
        supervisor.hear();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        supervisor.store.current().error.as_deref(),
        Some("the GPU clock helper ended: code 7")
    );
}

#[test]
fn a_killed_helper_gets_a_moment_to_be_gone() {
    let process = Scripted {
        killed_ends_in: Some(3),
        ..Scripted::default()
    };
    let (mut supervisor, _) = scripted(process, true, Duration::ZERO);
    supervisor.step(ON);
    std::thread::sleep(Duration::from_millis(1));
    supervisor.hear();
    assert_eq!(
        supervisor.store.current().error.as_deref(),
        Some("the GPU clock helper was killed: an NVML call has not returned for 0 s")
    );
}

/// Stuck in the driver, a killed process can stay: no second one meanwhile,
/// and nothing waits for it for ever.
#[test]
fn no_helper_starts_while_a_killed_one_is_not_gone() {
    let process = Scripted::default();
    let released = process.released.clone();
    let (mut supervisor, launches) = scripted(process, true, Duration::ZERO);
    supervisor.step(ON);
    std::thread::sleep(Duration::from_millis(1));
    for _ in 0..3 {
        supervisor.step(ON);
    }
    let error = supervisor.store.current().error.unwrap();
    assert!(error.ends_with("(it is not gone yet)"), "{error}");
    assert_eq!(launches.lock().unwrap().len(), 1);
    released.store(true, Ordering::Relaxed);
    supervisor.step(ON);
    assert_eq!(launches.lock().unwrap().len(), 2);
}

/// A helper that crashed while it freed the clocks may have left them fixed.
#[test]
fn only_a_helper_that_ends_badly_at_the_end_is_warned_of() {
    for dirty in [false, true] {
        let process = Scripted {
            ends_in: Some(3),
            dirty,
            ..Scripted::default()
        };
        let (mut supervisor, _) = scripted(process, true, NEVER);
        let log = Captured::default();
        tracing::subscriber::with_default(capturing(&log), || {
            supervisor.step(ON);
            supervisor.finish();
        });
        let warned = log.lines_with(" WARN ");
        assert_eq!(warned.len(), usize::from(dirty), "{}", log.text());
        assert_eq!(log.lines_with("ended badly").len(), usize::from(dirty));
        assert_eq!(log.lines_with("code 7").len(), usize::from(dirty));
    }
}
