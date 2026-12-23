//! #418: a real parent and a real child of it (the Windows job).

use super::hold;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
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

/// The ping that process `cmd` started, if it has by now.
fn ping_of(cmd: u32) -> Option<u32> {
    // SAFETY: the snapshot is owned at once; the entry is a plain C struct
    // with its size set, and outlives both calls.
    unsafe {
        let list = OwnedHandle::from_raw_handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0));
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(list.as_raw_handle(), &mut entry);
        while more != 0 {
            let name = String::from_utf16_lossy(&entry.szExeFile).to_lowercase();
            if entry.th32ParentProcessID == cmd && name.starts_with("ping.exe") {
                return Some(entry.th32ProcessID);
            }
            more = Process32NextW(list.as_raw_handle(), &mut entry);
        }
    }
    None
}

/// What `look` finds within 20 s.
fn within_20_s<T>(what: &str, look: impl Fn() -> Option<T>) -> T {
    let since = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(since.elapsed() < Duration::from_secs(20), "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn open(pid: u32) -> OwnedHandle {
    // SAFETY: no pointers; the handle is owned at once.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        assert!(!process.is_null(), "process {pid} runs");
        OwnedHandle::from_raw_handle(process)
    }
}

/// This test's own exe once more, as the app; its child, and that one's child.
fn an_app(told: &Path) -> (Child, [OwnedHandle; 2]) {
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
    let cmd: u32 = within_20_s("child", || std::fs::read_to_string(told).ok())
        .parse()
        .unwrap();
    let ping = within_20_s("grandchild", || ping_of(cmd));
    let children = [open(cmd), open(ping)];
    for child in &children {
        assert!(!ends_within(child, 250), "it runs on");
    }
    (app, children)
}

/// Both generations end, after `how` the app ended.
fn assert_gone(children: &[OwnedHandle; 2], how: &str) {
    for (child, name) in children.iter().zip(["cmd", "ping"]) {
        assert!(ends_within(child, 5_000), "{how}: {name} runs on");
    }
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

    let (mut app, children) = an_app(&dir.path().join("killed"));
    app.kill().unwrap();
    app.wait().unwrap();
    assert_gone(&children, "killed");

    // An end of its own keeps its code: the keeper reads it.
    let crash = 0xC000_0409_u32 as i32;
    for (how, code) in [("0", 0), ("3", 3), ("abort", crash)] {
        let (mut app, children) = an_app(&dir.path().join(how));
        let mut stdin = app.stdin.take().unwrap();
        std::io::Write::write_all(&mut stdin, format!("{how}\n").as_bytes()).unwrap();
        assert_eq!(app.wait().unwrap().code(), Some(code));
        assert_gone(&children, how);
    }
}
