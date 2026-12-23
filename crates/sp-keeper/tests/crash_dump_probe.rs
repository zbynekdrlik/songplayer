//! TEMPORARY (#418): does a crash still leave its WER dump in the job?
#![cfg(windows)]

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

fn crash(how: &str) -> bool {
    let mut app = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_crash_leaves_its_dump", "--nocapture"])
        .env("PROBE_CRASH", how)
        .stdin(Stdio::null())
        // CREATE_DEFAULT_ERROR_MODE: the runner's own hides crashes from WER.
        .creation_flags(0x0400_0000)
        .spawn()
        .unwrap();
    let pid = app.id();
    let t = std::time::Instant::now();
    let code = app.wait().unwrap().code();
    let end = t.elapsed();
    std::thread::sleep(Duration::from_secs(8));
    let mine: Vec<String> = std::fs::read_dir("C:\\dumps")
        .map(|d| {
            d.flatten()
                .map(|e| format!("{:?} {}", e.file_name(), e.metadata().unwrap().len()))
                .filter(|n| n.contains(&format!(".{pid}.")))
                .collect()
        })
        .unwrap_or_default();
    println!("{how}: code {code:x?} after {end:?}: dumps {mine:?}");
    !mine.is_empty()
}

#[test]
fn a_crash_leaves_its_dump() {
    if let Ok(how) = std::env::var("PROBE_CRASH") {
        if how.starts_with("job") {
            sp_keeper::hold_children().unwrap();
        }
        if how.ends_with("abort") {
            std::process::abort();
        }
        // SAFETY: none, on purpose: an access violation.
        unsafe { std::ptr::null_mut::<u8>().write_volatile(1) };
    }
    let got = ["free abort", "job abort", "free av", "job av"].map(|how| (how, crash(how)));
    assert!(got.iter().all(|(_, dump)| *dump), "{got:?}");
}
