//! #384: a finished upload waits for its import on disk, so a restart
//! imports it after all.

use super::*;

fn upload(dir: &Path, uid: &str, bytes: &[u8]) -> Finished {
    let path = dir.join(format!("{uid}.part"));
    std::fs::write(&path, bytes).unwrap();
    Finished {
        path,
        name: format!("{uid}.jpg"),
        size: bytes.len() as u64,
    }
}

#[test]
fn a_kept_upload_is_left_for_the_next_start_with_its_presentation_and_name() {
    let dir = tempfile::tempdir().unwrap();
    let kept = keep(
        dir.path(),
        1409,
        "u1-21",
        upload(dir.path(), "u1-21", b"jpeg"),
        5_000,
    )
    .unwrap();
    assert!(kept.path.exists(), "the file is kept for the import");
    assert!(
        !dir.path().join("u1-21.part").exists(),
        "no longer a part: a start keeps it"
    );
    // A new process reads it back.
    let left = left(dir.path());
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].uid, "u1-21");
    assert_eq!(left[0].presentation_id, 1409);
    assert_eq!(left[0].finished, kept);
    assert_eq!(std::fs::read(&left[0].finished.path).unwrap(), b"jpeg");
}

#[test]
fn what_is_left_comes_back_in_the_order_it_was_sent() {
    let dir = tempfile::tempdir().unwrap();
    // Sent 21, 22, 23 by one process, then 2 more by the next one (its
    // numbers start again at 1, its times are later).
    for (uid, at) in [
        ("u7-23", 3_000),
        ("u7-21", 1_000),
        ("u9-1", 4_000),
        ("u7-22", 2_000),
        ("u9-2", 4_000),
    ] {
        keep(dir.path(), 5, uid, upload(dir.path(), uid, b"x"), at).unwrap();
    }
    let order: Vec<String> = left(dir.path()).into_iter().map(|p| p.uid).collect();
    assert_eq!(order, ["u7-21", "u7-22", "u7-23", "u9-1", "u9-2"]);
}

#[test]
fn a_forgotten_upload_is_not_left_and_a_record_without_its_file_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let a = keep(dir.path(), 5, "u1-1", upload(dir.path(), "u1-1", b"a"), 1).unwrap();
    keep(dir.path(), 5, "u1-2", upload(dir.path(), "u1-2", b"b"), 2).unwrap();
    // The import deleted its file, then forgot it.
    std::fs::remove_file(&a.path).unwrap();
    forget(dir.path(), "u1-1");
    // An import that died between deleting the file and forgetting it.
    let c = keep(dir.path(), 5, "u1-3", upload(dir.path(), "u1-3", b"c"), 3).unwrap();
    std::fs::remove_file(&c.path).unwrap();
    let order: Vec<String> = left(dir.path()).into_iter().map(|p| p.uid).collect();
    assert_eq!(order, ["u1-2"]);
    assert!(
        !dir.path().join("u1-3.ready.json").exists(),
        "a record whose file is gone is removed"
    );
}

#[test]
fn nothing_is_left_in_an_empty_or_missing_directory() {
    let dir = tempfile::tempdir().unwrap();
    assert!(left(dir.path()).is_empty());
    assert!(left(&dir.path().join("none")).is_empty());
}

#[test]
fn two_uploads_sent_in_one_millisecond_keep_their_numbers_order() {
    let dir = tempfile::tempdir().unwrap();
    for uid in ["u9-10", "u9-2", "u9-1"] {
        keep(dir.path(), 5, uid, upload(dir.path(), uid, b"x"), 4_000).unwrap();
    }
    let order: Vec<String> = left(dir.path()).into_iter().map(|p| p.uid).collect();
    assert_eq!(order, ["u9-1", "u9-2", "u9-10"], "by number, never as text");
}

#[test]
fn forget_says_what_it_could_not_remove_and_a_gone_file_is_no_failure() {
    let dir = tempfile::tempdir().unwrap();
    keep(dir.path(), 5, "u1-1", upload(dir.path(), "u1-1", b"a"), 1).unwrap();
    assert_eq!(forget(dir.path(), "u1-1"), 0, "both removed");
    assert_eq!(forget(dir.path(), "u1-1"), 0, "both gone already");
    // A directory where the file was: it cannot be removed as a file.
    std::fs::create_dir(dir.path().join("u1-2.ready")).unwrap();
    std::fs::write(dir.path().join("u1-2.ready").join("x"), b"x").unwrap();
    assert_eq!(forget(dir.path(), "u1-2"), 1);
}
