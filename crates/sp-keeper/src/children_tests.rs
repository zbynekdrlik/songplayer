//! #418: a real parent and a real child of it (the Windows job).

use super::hold;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

/// Set for the process that plays the app; the file it writes its child's id to.
const PARENT: &str = "SP_KEEPER_TEST_PARENT";

/// The app: it holds what it starts, starts a program that runs on, and ends
/// with the code it reads, or crashes.
fn play_the_app(told: &str) -> ! {
    hold().expect("the app's job");
    // Two generations: cmd starts ping.
    let child = Command::new("cmd")
        .args(["/d", "/c", "ping -n 600 127.0.0.1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the child starts");
    std::fs::write(format!("{told}.new"), child.id().to_string()).unwrap();
    std::fs::rename(format!("{told}.new"), told).unwrap();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    if line.trim() == "abort" {
        std::process::abort();
    }
    std::process::exit(line.trim().parse().unwrap());
}

/// This test's own exe once more, as the app; and its child's process.
fn an_app(told: &Path) -> (Child, OwnedHandle) {
    let app = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "children::tests::what_the_app_starts_ends_with_it",
        ])
        .env(PARENT, told)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let since = Instant::now();
    let pid: u32 = loop {
        if let Ok(pid) = std::fs::read_to_string(told) {
            break pid.parse().unwrap();
        }
        assert!(since.elapsed() < Duration::from_secs(20), "no child");
        std::thread::sleep(Duration::from_millis(20));
    };
    // SAFETY: no pointers; the handle is owned at once.
    let child = unsafe {
        let child = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        assert!(!child.is_null(), "the child runs");
        OwnedHandle::from_raw_handle(child)
    };
    assert!(!ends_within(&child, 500), "the child runs on");
    (app, child)
}

fn ends_within(process: &OwnedHandle, ms: u32) -> bool {
    // SAFETY: the process handle is open.
    unsafe { WaitForSingleObject(process.as_raw_handle(), ms) == WAIT_OBJECT_0 }
}

#[test]
fn what_the_app_starts_ends_with_it() {
    if let Ok(told) = std::env::var(PARENT) {
        play_the_app(&told);
    }
    let dir = tempfile::tempdir().unwrap();

    let (mut app, child) = an_app(&dir.path().join("killed"));
    app.kill().unwrap();
    app.wait().unwrap();
    assert!(ends_within(&child, 5_000), "killed: its child runs on");

    // An end of its own keeps its code: the keeper reads it.
    let crash = 0xC000_0409_u32 as i32;
    for (how, code) in [("0", 0), ("3", 3), ("abort", crash)] {
        let (mut app, child) = an_app(&dir.path().join(how));
        let mut stdin = app.stdin.take().unwrap();
        std::io::Write::write_all(&mut stdin, format!("{how}\n").as_bytes()).unwrap();
        assert_eq!(app.wait().unwrap().code(), Some(code));
        assert!(ends_within(&child, 5_000), "{how}: its child runs on");
    }
}
