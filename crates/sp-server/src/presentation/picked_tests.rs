use super::*;

fn file(dir: &std::path::Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn the_page_gets_a_key_the_name_and_the_size_never_the_path() {
    let dir = tempfile::tempdir().unwrap();
    let files = PickedFiles::default();
    let told = files.add(vec![
        file(dir.path(), "Žltá.jpg", b"12345"),
        file(dir.path(), "b.mp4", b"1"),
    ]);
    assert_eq!(
        serde_json::to_value(&told).unwrap(),
        serde_json::json!([
            {"key": 0, "name": "Žltá.jpg", "size": 5},
            {"key": 1, "name": "b.mp4", "size": 1},
        ])
    );
    // The next choice goes on counting: the first files may still be sent.
    let more = files.add(vec![file(dir.path(), "c.mp3", b"77")]);
    assert_eq!((more[0].key, more[0].size), (2, 2));
    assert_eq!(files.part(0, 0, 5).unwrap(), b"12345");
}

#[test]
fn a_part_is_the_files_bytes_from_its_start() {
    let dir = tempfile::tempdir().unwrap();
    let files = PickedFiles::default();
    files.add(vec![file(dir.path(), "a.bin", b"0123456789")]);
    assert_eq!(files.part(0, 0, 4).unwrap(), b"0123");
    assert_eq!(files.part(0, 4, 4).unwrap(), b"4567");
    assert_eq!(
        files.part(0, 8, 4).unwrap(),
        b"89",
        "the last one is shorter"
    );
}

#[test]
fn a_part_is_never_longer_than_an_upload_part() {
    let dir = tempfile::tempdir().unwrap();
    let files = PickedFiles::default();
    files.add(vec![file(
        dir.path(),
        "a.bin",
        &vec![7; CHUNK as usize + 9],
    )]);
    assert_eq!(files.part(0, 0, u64::MAX).unwrap().len() as u64, CHUNK);
}

#[test]
fn a_file_nobody_picked_or_that_is_gone_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let files = PickedFiles::default();
    let path = file(dir.path(), "a.bin", b"1");
    files.add(vec![path.clone()]);
    assert!(files.part(1, 0, 1).is_err(), "never picked");
    std::fs::remove_file(path).unwrap();
    assert!(files.part(0, 0, 1).is_err(), "gone since");
    let told = files.add(vec![dir.path().join("a.bin")]);
    assert_eq!(told[0].size, 0, "listed, and refused by the upload");
}
