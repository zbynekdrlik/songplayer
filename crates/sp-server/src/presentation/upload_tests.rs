//! #362: an upload in parts — any order, a resend rewrites, `finish` only
//! with every part, the right size and the right sha256.

use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::{CHUNK, IDLE, MAX_SIZE, UploadError, Uploads, part_len, parts, valid_name};

fn file(size: u64) -> Vec<u8> {
    (0..size).map(|i| (i % 251) as u8).collect()
}

fn sha(bytes: &[u8]) -> String {
    crate::test_item::hex(&Sha256::digest(bytes))
}

fn part(bytes: &[u8], index: u64) -> &[u8] {
    let start = (index * CHUNK) as usize;
    &bytes[start..(start + CHUNK as usize).min(bytes.len())]
}

#[test]
fn the_parts_of_a_size() {
    assert_eq!(parts(1), 1);
    assert_eq!(parts(CHUNK), 1);
    assert_eq!(parts(CHUNK + 1), 2);
    assert_eq!(part_len(CHUNK + 5, 0), Some(CHUNK));
    assert_eq!(part_len(CHUNK + 5, 1), Some(5));
    assert_eq!(part_len(CHUNK + 5, 2), None);
    assert_eq!(part_len(CHUNK, 1), None);
    assert_eq!(part_len(10, u64::MAX), None, "an index that overflows");
}

#[test]
fn a_plain_name_only() {
    assert!(valid_name("IMG_0042.MOV"));
    assert!(valid_name(&"é".repeat(200)));
    assert!(!valid_name(&"a".repeat(201)));
    assert!(!valid_name(""));
    assert!(!valid_name("../x.mp4"));
    assert!(!valid_name("a\\b.mp4"));
    assert!(!valid_name("a\nb"));
}

#[tokio::test]
async fn parts_in_any_order_and_a_resend_make_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let up = Uploads::new(dir.path().join("uploads"));
    let bytes = file(CHUNK * 2 + 7);
    let now = Instant::now();
    let uid = up.start(1, "clip.mp4", bytes.len() as u64, now).unwrap();
    up.put(1, &uid, 2, part(&bytes, 2), now).unwrap();
    assert_eq!(
        up.finish(1, &uid, Some(&sha(&bytes))).await,
        Err(UploadError::Missing(2))
    );
    let wrong = vec![0u8; CHUNK as usize];
    up.put(1, &uid, 0, &wrong, now).unwrap();
    up.put(1, &uid, 1, part(&bytes, 1), now).unwrap();
    assert_eq!(
        up.finish(1, &uid, Some(&sha(&bytes))).await,
        Err(UploadError::Checksum)
    );
    up.put(1, &uid, 0, part(&bytes, 0), now).unwrap(); // the resend rewrites
    let done = up
        .finish(1, &uid, Some(&sha(&bytes).to_uppercase()))
        .await
        .unwrap();
    assert_eq!(done.name, "clip.mp4");
    assert_eq!(done.size, bytes.len() as u64);
    assert_eq!(std::fs::read(&done.path).unwrap(), bytes);
    assert_eq!(
        up.finish(1, &uid, Some(&sha(&bytes))).await,
        Err(UploadError::Unknown),
        "a finished upload is gone"
    );
}

#[tokio::test]
async fn a_part_must_fit_the_announced_size() {
    let dir = tempfile::tempdir().unwrap();
    let up = Uploads::new(dir.path());
    let now = Instant::now();
    let uid = up.start(1, "a.mp3", 10, now).unwrap();
    assert_eq!(up.put(1, &uid, 0, &[1; 9], now), Err(UploadError::Part));
    assert_eq!(up.put(1, &uid, 0, &[1; 11], now), Err(UploadError::Part));
    assert_eq!(up.put(1, &uid, 1, &[1; 10], now), Err(UploadError::Part));
    assert_eq!(
        up.put(1, "nope", 0, &[1; 10], now),
        Err(UploadError::Unknown)
    );
    up.put(1, &uid, 0, &[1; 10], now).unwrap();
    let done = up.finish(1, &uid, None).await.unwrap();
    assert_eq!(
        std::fs::read(done.path).unwrap(),
        vec![1; 10],
        "no sha256: whole parts suffice"
    );
}

#[test]
fn a_size_or_a_name_out_of_bounds_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let up = Uploads::new(dir.path());
    let now = Instant::now();
    assert_eq!(up.start(1, "a", 0, now), Err(UploadError::Size));
    assert_eq!(up.start(1, "a", MAX_SIZE + 1, now), Err(UploadError::Size));
    assert!(up.start(1, "a", MAX_SIZE, now).is_ok());
    assert_eq!(up.start(1, "../a", 5, now), Err(UploadError::Name));
}

#[test]
fn an_idle_upload_is_swept_with_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let up = Uploads::new(dir.path());
    let t0 = Instant::now();
    let old = up.start(1, "old.mp4", 5, t0).unwrap();
    let fresh = up.start(1, "new.mp4", 5, t0).unwrap();
    up.put(1, &fresh, 0, &[2; 5], t0 + Duration::from_secs(1800))
        .unwrap();
    assert_eq!(up.sweep(t0 + IDLE - Duration::from_secs(1)), 0);
    assert_eq!(up.sweep(t0 + IDLE), 1);
    assert!(!up.dir().join(format!("{old}.part")).exists());
    assert!(up.dir().join(format!("{fresh}.part")).exists());
    assert_eq!(
        up.put(1, &old, 0, &[2; 5], t0 + IDLE),
        Err(UploadError::Unknown)
    );
    assert_eq!(
        up.sweep(t0 + IDLE + Duration::from_secs(1800)),
        1,
        "then the fresh one"
    );
}

#[tokio::test]
async fn an_upload_belongs_to_its_presentation_and_orphans_are_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let up = Uploads::new(dir.path());
    let now = Instant::now();
    let uid = up.start(1, "a.png", 3, now).unwrap();
    assert_eq!(up.put(2, &uid, 0, &[1; 3], now), Err(UploadError::Unknown));
    up.put(1, &uid, 0, &[1; 3], now).unwrap();
    assert_eq!(up.finish(2, &uid, None).await, Err(UploadError::Unknown));
    let left = up.start(1, "b.png", 3, now).unwrap();
    std::fs::write(dir.path().join("keep.txt"), b"x").unwrap();
    let fresh = Uploads::new(dir.path());
    assert_eq!(
        fresh.clear_orphans(),
        2,
        "both part files of the old process"
    );
    assert!(!dir.path().join(format!("{left}.part")).exists());
    assert!(dir.path().join("keep.txt").exists(), "only part files go");
    assert_eq!(Uploads::new(dir.path().join("none")).clear_orphans(), 0);
}

#[test]
fn the_limits_are_the_ones_named() {
    assert_eq!(CHUNK, 8 * 1024 * 1024);
    assert_eq!(MAX_SIZE, 4 * 1024 * 1024 * 1024);
    assert_eq!(IDLE, Duration::from_secs(3_600));
}
