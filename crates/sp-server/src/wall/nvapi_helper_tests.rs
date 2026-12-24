//! #414: the NVAPI helper's loop, and SongPlayer's end over real child
//! processes that answer, die, hang and talk rubbish.

use std::cell::Cell;
use std::process::Command;
use std::sync::mpsc::RecvError;

use super::*;
use crate::playback::gpu_clocks::link::start;
use crate::wall::fake::snv_nvidia;

const LONG: Duration = Duration::from_secs(20);

fn failed(facts: &NvidiaFacts) -> &str {
    let NvidiaFacts::Read {
        connected: Err(why),
        grids: Err(same),
    } = facts
    else {
        panic!("an answer: {facts:?}");
    };
    assert_eq!(why, same);
    why
}

#[test]
fn the_helper_answers_every_line_and_ends_with_its_input() {
    let (stuck, called) = channel::<()>();
    let mut said = Vec::new();
    let input = std::io::Cursor::new("\n\n");
    let end = move || stuck.send(()).unwrap();
    assert_eq!(serve(input, &mut said, snv_nvidia, LONG, end), 0);
    assert_eq!(called.recv(), Err(RecvError), "it was not stuck");
    let mut said = said.as_slice();
    for _ in 0..2 {
        assert_eq!(next_answer(&mut said), Some(Ok(snv_nvidia())));
    }
    assert_eq!(next_answer(&mut said), None);
}

#[test]
fn a_read_that_hangs_past_the_end_of_its_input_ends_the_helper() {
    let (stuck, called) = channel::<()>();
    let read = move || {
        called.recv_timeout(LONG).expect("ended");
        NvidiaFacts::NoDriver
    };
    let input = std::io::Cursor::new("\n");
    let end = move || stuck.send(()).unwrap();
    assert_eq!(serve(input, Vec::new(), read, Duration::ZERO, end), 0);
}

/// A helper that runs `script`, `sh`'s or (Windows) `cmd`'s.
fn child(script: &str) -> Result<Started, String> {
    let (shell, flag) = if cfg!(windows) {
        ("cmd", "/C")
    } else {
        ("sh", "-c")
    };
    let mut command = Command::new(shell);
    command.args([flag, script]);
    start(command)
}

/// A child that never answers and ends with its stdin.
const SILENT: &str = if cfg!(windows) {
    "more >nul"
} else {
    "cat >/dev/null"
};

#[test]
fn a_helper_that_dies_is_told_with_its_code_and_replaced_after_the_wait() {
    let starts = Cell::new(0);
    let launch = || {
        starts.set(starts.get() + 1);
        child("exit 7")
    };
    let mut client = Client::new(launch, LONG, LONG);
    let first = client.ask();
    failed(&first);
    assert_eq!(client.ask(), first, "from memory");
    assert_eq!(starts.get(), 1);

    client.retry = Duration::ZERO;
    let deadline = Instant::now() + LONG;
    while starts.get() == 1 {
        assert!(Instant::now() < deadline);
        client.ask();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_helper_that_hangs_is_killed_and_no_second_one_runs_beside_it() {
    struct Stuck(std::sync::Arc<std::sync::atomic::AtomicBool>);
    impl Process for Stuck {
        fn exited(&mut self) -> Option<crate::playback::gpu_clocks::link::Exit> {
            None
        }
        fn kill(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let killed = std::sync::Arc::default();
    let starts = Cell::new(0);
    let launch = || {
        starts.set(starts.get() + 1);
        let mut started = child(SILENT)?;
        started.process = Box::new(Stuck(std::sync::Arc::clone(&killed)));
        Ok(started)
    };
    let mut client = Client::new(launch, Duration::from_millis(20), Duration::ZERO);
    assert_eq!(failed(&client.ask()), "NVAPI did not answer within 20ms",);
    assert!(killed.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        failed(&client.ask()),
        "the last NVAPI helper is not gone yet"
    );
    assert_eq!(starts.get(), 1);
}

#[test]
fn rubbish_and_a_failed_start_are_told() {
    let mut client = Client::new(|| child("echo hello"), LONG, LONG);
    let facts = client.ask();
    let why = failed(&facts);
    assert!(
        why.starts_with("the NVAPI helper said no answer but \"hello"),
        "{why}"
    );

    let mut client = Client::new(|| Err("no exe".to_string()), LONG, LONG);
    assert_eq!(failed(&client.ask()), "no exe");
}

/// The helper is asked again and again, one process for all.
#[cfg(unix)]
#[test]
fn one_helper_answers_every_ask() {
    let answer = serde_json::to_string(&snv_nvidia()).unwrap();
    let starts = Cell::new(0);
    let launch = || {
        starts.set(starts.get() + 1);
        child(&format!("while read -r _; do echo '{answer}'; done"))
    };
    let mut client = Client::new(launch, LONG, LONG);
    for _ in 0..3 {
        assert_eq!(client.ask(), snv_nvidia());
    }
    assert_eq!(starts.get(), 1);
}

/// SongPlayer's own process never loads the driver's DLL.
#[test]
fn only_the_helper_s_glue_loads_nvapi() {
    let windows = include_str!("win.rs");
    assert!(!windows.contains("libloading") && !windows.contains("nvapi_win"));
    assert!(include_str!("nvapi_win.rs").contains("nvapi64.dll"));
}
