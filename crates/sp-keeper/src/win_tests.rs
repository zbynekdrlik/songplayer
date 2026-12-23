//! The glue against real processes (the Windows job).

use super::*;

/// A process that ends with `code` once its stdin closes.
fn child(code: u32) -> std::process::Child {
    Command::new("cmd")
        .args(["/d", "/q", "/c", &format!("set /p x= & exit {code}")])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .expect("cmd starts")
}

#[test]
fn a_real_end_is_read_with_its_code_and_its_time() {
    let mut process = child(3);
    let (created, exited) = times(process.as_raw_handle()).unwrap();
    assert_eq!(exited, 0);
    let app = App::open(process.id(), Some(created));
    drop(process.stdin.take());
    let ended = app.wait().unwrap();
    assert_eq!((ended.exit_code, ended.planned), (Some(3), false));
    process.wait().unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let ago_ms = now.as_millis() as i64 - ended.at_ms;
    assert!((0..60_000).contains(&ago_ms), "{ago_ms}");
    assert!(ended.ran_s < 60, "{}", ended.ran_s);
}

#[test]
fn a_kept_process_can_announce_its_end() {
    let mut process = child(7);
    let pid = process.id();
    assert!(!kept(pid));
    assert!(!announce_planned_end(pid));
    let app = App::open(pid, None);
    assert!(kept(pid));
    assert!(announce_planned_end(pid));
    drop(process.stdin.take());
    let ended = app.wait().unwrap();
    assert_eq!((ended.exit_code, ended.planned), (Some(7), true));
    drop(app);
    assert!(!kept(pid));
    process.wait().unwrap();
}

#[test]
fn another_process_with_the_same_id_is_not_the_app() {
    let mut process = child(0);
    let app = App::open(process.id(), Some(1));
    assert!(app.wait().unwrap_err().contains("before it was watched"));
    drop(process.stdin.take());
    process.wait().unwrap();
}

#[test]
fn a_running_process_is_found_by_its_exe() {
    let mut process = child(0);
    let found = running(&["CMD.EXE"]).unwrap();
    assert!(
        found.iter().any(|(pid, _)| *pid == process.id()),
        "{found:?}"
    );
    assert!(running(&["no-such-program.exe"]).unwrap().is_empty());
    drop(process.stdin.take());
    process.wait().unwrap();
}

#[test]
fn an_app_whose_end_was_not_seen_counts_as_running() {
    let mut process = child(0);
    let dir = tempfile::tempdir().unwrap();
    let mut pc = Pc {
        exe: PathBuf::new(),
        data_dir: dir.path().to_path_buf(),
        run: 0,
        ended: None,
    };
    // Another creation time: the wait for it is refused, the process lives.
    let ended = pc.wait_end(App::open(process.id(), Some(1)));
    assert_eq!((ended.exit_code, pc.ended), (None, None));
    drop(process.stdin.take());
    let ended = pc.wait_end(App::open(process.id(), None));
    assert_eq!((ended.exit_code, pc.ended), (Some(0), Some(process.id())));
    process.wait().unwrap();
}
