//! #317: the GPU clock helper as a REAL process, over a card in a directory:
//! what SongPlayer does when it dies by a signal, stops answering, says
//! rubbish or cannot be started, and that none outlives its stdin.
//!
//! The helper process is this test binary itself: [`helper_process`] run by
//! name with [`CARD_DIR`] set. The test harness writes to stdout, so `sh`
//! gives the helper the pipe as file 3 (and `exec` keeps it one process).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use sp_core::gpu_clocks::{GpuClocksState, GpuClocksStatus};

use super::card::{Card, CardError, Clocks, Opened};
use super::helper::{STUCK_EXIT, end_now, serve};
use super::link::{Exit, Process, Started, start};
use super::{EXIT_WAIT, GpuClocksStore, Parts, hold_until};

/// The card's directory: `fixed` is there while its clocks are fixed (by
/// whatever process), `hang` makes its calls hang, `pids` lists the helpers.
const CARD_DIR: &str = "SP_TEST_GPU_CARD_DIR";
const OWED: &str = "SP_TEST_GPU_CLOCKS_OWED";

struct DirCard(PathBuf);

impl DirCard {
    fn pass_hang(&self) {
        while self.0.join("hang").exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn free(&self) -> Result<(), CardError> {
        self.pass_hang();
        match fs::remove_file(self.0.join("fixed")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(CardError::Failed(e.to_string()))
            }
            _ => Ok(()),
        }
    }
}

impl Card for DirCard {
    fn name(&self) -> &str {
        "a card in a directory"
    }
    fn max_graphics(&mut self) -> Result<u32, CardError> {
        Ok(2100)
    }
    fn memory_clocks(&mut self) -> Result<Vec<u32>, CardError> {
        Ok(vec![9501])
    }
    fn graphics_clocks(&mut self, _memory_mhz: u32) -> Result<Vec<u32>, CardError> {
        Ok(vec![1785])
    }
    fn lock_graphics(&mut self, _mhz: u32) -> Result<(), CardError> {
        self.pass_hang();
        fs::write(self.0.join("fixed"), "").map_err(|e| CardError::Failed(e.to_string()))
    }
    fn lock_memory(&mut self, _mhz: u32) -> Result<(), CardError> {
        Ok(())
    }
    fn free_graphics(&mut self) -> Result<(), CardError> {
        self.free()
    }
    fn free_memory(&mut self) -> Result<(), CardError> {
        self.free()
    }
    fn clocks(&mut self) -> Result<Clocks, CardError> {
        Ok(Clocks {
            graphics_mhz: 1785,
            memory_mhz: 9501,
            reasons: None,
        })
    }
}

/// The helper process when [`CARD_DIR`] is set; run as a plain test, a
/// helper whose input is empty: it never touches a card and ends well.
#[test]
fn helper_process() {
    let Some(dir) = std::env::var_os(CARD_DIR).map(PathBuf::from) else {
        let mut said = Vec::new();
        let open = || -> Opened { panic!("no card is looked for") };
        let code = serve(std::io::empty(), &mut said, false, open, || {});
        assert_eq!(code, 0);
        assert_eq!(said.iter().filter(|b| **b == b'\n').count(), 1);
        return;
    };
    let mut pids = File::options()
        .create(true)
        .append(true)
        .open(dir.join("pids"))
        .unwrap();
    writeln!(pids, "{}", std::process::id()).unwrap();
    let output = File::options().write(true).open("/dev/fd/3").unwrap();
    let open = || Opened::Card(Box::new(DirCard(dir.clone())));
    let owed = std::env::var_os(OWED).is_some();
    std::process::exit(serve(std::io::stdin(), output, owed, open, end_now));
}

fn helper_command(dir: &Path, owed: bool) -> Command {
    let mut command = Command::new("sh");
    command
        .args(["-c", r#"exec "$0" "$@" 3>&1 >/dev/null"#])
        .arg(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "playback::gpu_clocks::process_tests::helper_process",
        ])
        .arg("--nocapture")
        .env(CARD_DIR, dir);
    if owed {
        command.env(OWED, "1");
    }
    command
}

/// Polls `done` until it holds (bounded: 20 s, a loaded runner starts
/// processes slowly).
fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn signal(name: &str, pid: u32) {
    let sent = Command::new("kill")
        .args([name, &pid.to_string()])
        .status()
        .unwrap();
    assert!(sent.success(), "kill {name} {pid}");
}

/// SongPlayer's `gpu-clocks` thread over helper processes.
struct Rig {
    dir: tempfile::TempDir,
    enabled: Arc<AtomicBool>,
    store: &'static GpuClocksStore,
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Rig {
    /// The box's rig: the switch as `enabled`, a song playing.
    fn new(enabled: bool, restart_first: Duration) -> Self {
        Self::over(
            enabled,
            restart_first,
            Duration::from_secs(60),
            |dir, owed| start(helper_command(dir, owed)),
        )
    }

    fn over(
        enabled: bool,
        restart_first: Duration,
        hung_after: Duration,
        launch: impl Fn(&Path, bool) -> Result<Started, String> + Send + 'static,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let card = dir.path().to_path_buf();
        let enabled = Arc::new(AtomicBool::new(enabled));
        let store: &'static GpuClocksStore = Box::leak(Box::default());
        let parts = Parts {
            launch: move |owed| launch(&card, owed),
            playing: || true,
            store,
            step_every: Duration::from_millis(5),
            settings_every: Duration::from_secs(1),
            hung_after,
            restart_first,
        };
        let (stop, stopped) = std::sync::mpsc::channel();
        let switch = enabled.clone();
        let thread = std::thread::spawn(move || hold_until(&stopped, parts, &switch));
        Self {
            dir,
            enabled,
            store,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    fn status(&self) -> GpuClocksStatus {
        self.store.current()
    }

    fn error(&self) -> String {
        self.status().error.unwrap_or_default()
    }

    fn fixed(&self) -> bool {
        self.dir.path().join("fixed").exists()
    }

    fn hang(&self) {
        fs::write(self.dir.path().join("hang"), "").unwrap();
    }

    /// Every helper started so far.
    fn pids(&self) -> Vec<u32> {
        let text = fs::read_to_string(self.dir.path().join("pids")).unwrap_or_default();
        text.lines().map(|l| l.parse().unwrap()).collect()
    }

    /// The helpers still there (one that ended is reaped by SongPlayer).
    fn alive(&self) -> Vec<u32> {
        let there = |pid: &u32| Path::new(&format!("/proc/{pid}")).exists();
        self.pids().into_iter().filter(there).collect()
    }

    fn wait_held(&self) {
        eventually("the clocks held", || {
            let status = self.status();
            status.state == GpuClocksState::Held && status.error.is_none()
        });
        assert!(self.fixed());
    }

    /// SongPlayer's shutdown; how long it took.
    fn shut_down(&mut self) -> Duration {
        let from = Instant::now();
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
        from.elapsed()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        drop(self.stop.take());
    }
}

const SOON: Duration = Duration::from_millis(50);
const NOT_IN_THIS_TEST: Duration = Duration::from_secs(600);

#[test]
fn a_helper_that_dies_by_a_signal_is_told_and_the_next_one_takes_the_clocks_over() {
    let mut rig = Rig::new(true, Duration::from_millis(700));
    rig.wait_held();
    let first = rig.pids();
    // No SEGV: Rust handles that one and runs on when no memory access failed.
    signal("-ABRT", first[0]);
    eventually("the death on the status", || {
        rig.error().contains("SIGABRT")
    });
    let status = rig.status();
    assert_eq!(status.state, GpuClocksState::Refused);
    assert!(status.enabled);
    assert_eq!(status.graphics_mhz, None);
    assert!(rig.fixed(), "a dead helper leaves them fixed");
    rig.wait_held();
    assert_eq!(rig.pids().len(), 2);
    assert_eq!(rig.alive(), rig.pids()[1..]);
    rig.shut_down();
    assert!(!rig.fixed());
    assert!(rig.alive().is_empty());
}

#[test]
fn a_helper_that_stops_answering_is_killed_and_replaced() {
    let mut rig = Rig::over(true, SOON, Duration::from_secs(2), |dir, owed| {
        start(helper_command(dir, owed))
    });
    rig.wait_held();
    let first = rig.pids()[0];
    signal("-STOP", first);
    eventually("the hang on the status", || {
        rig.store
            .hung()
            .is_some_and(|why| why.contains("has not returned"))
    });
    eventually("a second helper", || rig.pids().len() == 2);
    assert!(!rig.alive().contains(&first), "never two at once");
    rig.wait_held();
    assert_eq!(rig.store.hung(), None);
    rig.shut_down();
}

/// SongPlayer killed = the helper's stdin closes, nothing else.
#[test]
fn a_helper_whose_stdin_closes_frees_the_clocks_and_ends() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = start(helper_command(dir.path(), false)).unwrap();
    let fixed = dir.path().join("fixed");
    helper
        .input
        .write_all(b"{\"enabled\":true,\"playing\":true}\n")
        .unwrap();
    eventually("fixed", || fixed.exists());
    drop(helper.input);
    let exit = exit_of(helper.process.as_mut());
    assert!(exit.clean, "{}", exit.code);
    assert!(!fixed.exists());
    let mut said = String::new();
    helper.output.read_to_string(&mut said).unwrap();
    assert_eq!(said.lines().count(), 2, "one line a step: {said}");
}

/// The same with a driver call that never returns: it ends all the same.
#[test]
fn a_stuck_helper_does_not_outlive_its_stdin() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hang"), "").unwrap();
    let mut helper = start(helper_command(dir.path(), true)).unwrap();
    let closed = Instant::now();
    drop(helper.input);
    let exit = exit_of(helper.process.as_mut());
    assert!(closed.elapsed() >= EXIT_WAIT);
    assert_eq!(exit.code, format!("exit status: {STUCK_EXIT}"));
}

fn exit_of(process: &mut dyn Process) -> Exit {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(exit) = process.exited() {
            return exit;
        }
        assert!(Instant::now() < deadline, "the helper did not end");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_switch_off_frees_the_clocks_and_leaves_no_process() {
    let mut rig = Rig::new(true, NOT_IN_THIS_TEST);
    rig.wait_held();
    rig.enabled.store(false, Ordering::Relaxed);
    eventually("no helper", || {
        rig.status().state == GpuClocksState::Off && rig.alive().is_empty()
    });
    assert!(!rig.fixed());
    assert_eq!(rig.status().error, None);
    assert!(!rig.status().enabled);
    rig.enabled.store(true, Ordering::Relaxed);
    rig.wait_held();
    assert_eq!(rig.pids().len(), 2);
    rig.shut_down();
}

#[test]
fn a_switch_that_was_never_on_starts_no_process() {
    let mut rig = Rig::new(false, SOON);
    eventually("the status", || rig.status().since_ms.is_some());
    let since = rig.status().since_ms;
    std::thread::sleep(Duration::from_millis(100));
    rig.shut_down();
    assert_eq!(rig.status().since_ms, since, "off since the start");
    assert!(rig.pids().is_empty());
}

/// The helper died and the next one is far off: the switch going off still
/// frees what the dead one left fixed.
#[test]
fn a_lock_left_by_a_dead_helper_is_freed_when_the_switch_goes_off() {
    let mut rig = Rig::new(true, NOT_IN_THIS_TEST);
    rig.wait_held();
    signal("-KILL", rig.pids()[0]);
    eventually("the death", || rig.error().contains("SIGKILL"));
    rig.enabled.store(false, Ordering::Relaxed);
    eventually("freed, no helper", || {
        !rig.fixed() && rig.alive().is_empty() && rig.status().error.is_none()
    });
    assert_eq!(rig.pids().len(), 2);
    rig.shut_down();
}

/// The same at SongPlayer's shutdown.
#[test]
fn a_lock_left_by_a_dead_helper_is_freed_at_the_shutdown() {
    let mut rig = Rig::new(true, NOT_IN_THIS_TEST);
    rig.wait_held();
    signal("-KILL", rig.pids()[0]);
    eventually("the death", || rig.error().contains("SIGKILL"));
    rig.shut_down();
    assert!(!rig.fixed());
    assert!(rig.alive().is_empty());
}

#[test]
fn the_shutdown_does_not_wait_for_a_stuck_helper() {
    let mut rig = Rig::new(true, NOT_IN_THIS_TEST);
    rig.wait_held();
    rig.hang();
    let took = rig.shut_down();
    assert!(took < EXIT_WAIT + Duration::from_secs(5), "{took:?}");
    assert!(rig.fixed(), "it was stuck to the end");
    assert!(rig.alive().is_empty());
}

#[test]
fn a_helper_that_cannot_be_started_is_told_and_tried_ever_less_often() {
    let tries = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let tried = tries.clone();
    let mut rig = Rig::over(true, SOON, NOT_IN_THIS_TEST, move |dir, _| {
        tried.fetch_add(1, Ordering::Relaxed);
        start(Command::new(dir.join("sp-audio-host.exe")))
    });
    eventually("tried again", || tries.load(Ordering::Relaxed) >= 3);
    let error = rig.error();
    assert!(
        error.starts_with("the GPU clock helper could not be started: starting "),
        "{error}"
    );
    assert!(error.contains("sp-audio-host.exe failed"), "{error}");
    assert_eq!(rig.status().state, GpuClocksState::Refused);
    let took = rig.shut_down();
    assert!(took < EXIT_WAIT, "{took:?}");
}

#[test]
fn a_helper_that_says_rubbish_is_killed() {
    let mut rig = Rig::over(true, NOT_IN_THIS_TEST, NOT_IN_THIS_TEST, |dir, _| {
        let mut command = Command::new("sh");
        command
            .args(["-c", r#"echo $$ >"$0/pids"; echo NVML; exec sleep 60"#])
            .arg(dir);
        start(command)
    });
    eventually("told", || rig.error().contains(r#"no status but "NVML\n""#));
    assert_eq!(rig.pids().len(), 1);
    assert!(rig.alive().is_empty());
    rig.shut_down();
}
