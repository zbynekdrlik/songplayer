//! #364: the bundle's pin check and unpack.

use std::io::Write;

use super::*;

fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in files {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
    }
    buf.into_inner()
}

#[test]
fn a_zip_with_the_pinned_sum_is_unpacked_and_marked() {
    let tmp = tempfile::tempdir().unwrap();
    let z = zip_of(&[
        ("uxplay/bin/uxplay.exe", b"MZ"),
        ("uxplay/lib/gstreamer-1.0/libgstrtp.dll", b"x"),
    ]);
    let sum = sha256_hex(&z);
    let dir = tmp.path().join("u");
    let b = unpack(&z, &sum, &dir).unwrap();
    assert_eq!(b.root, dir.join("uxplay"));
    assert_eq!(std::fs::read(b.exe()).unwrap(), b"MZ");
    assert!(dir.join("uxplay/lib/gstreamer-1.0/libgstrtp.dll").is_file());
    assert_eq!(std::fs::read_to_string(dir.join(".complete")).unwrap(), sum);
}

#[test]
fn another_sum_unpacks_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let z = zip_of(&[("uxplay/bin/uxplay.exe", b"MZ")]);
    let dir = tmp.path().join("u");
    let err = unpack(&z, &"0".repeat(64), &dir).unwrap_err();
    assert!(err.contains("sha256"), "{err}");
    assert!(!dir.exists());
}

#[test]
fn an_entry_outside_the_bundle_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let z = zip_of(&[("../evil.dll", b"x"), ("uxplay/bin/uxplay.exe", b"MZ")]);
    let dir = tmp.path().join("u");
    let err = unpack(&z, &sha256_hex(&z), &dir).unwrap_err();
    assert!(err.contains("outside"), "{err}");
    assert!(!tmp.path().join("evil.dll").exists());
}

#[test]
fn a_bundle_with_no_exe_is_not_marked_installed() {
    let tmp = tempfile::tempdir().unwrap();
    let z = zip_of(&[("uxplay/README", b"x")]);
    let dir = tmp.path().join("u");
    assert!(unpack(&z, &sha256_hex(&z), &dir).is_err());
    assert!(!dir.join(".complete").exists());
}

#[test]
fn installed_needs_the_marker_and_a_new_unpack_replaces_an_old_one() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(installed(tmp.path()).is_none());
    let dir = install_dir(tmp.path());
    std::fs::create_dir_all(dir.join("stale")).unwrap();
    let z = zip_of(&[("uxplay/bin/uxplay.exe", b"MZ")]);
    unpack(&z, &sha256_hex(&z), &dir).unwrap();
    assert!(
        !dir.join("stale").exists(),
        "a half unpack before is cleared"
    );
    let b = installed(tmp.path()).expect("installed");
    assert_eq!(b.root, dir.join("uxplay"));
}

#[test]
fn the_url_and_the_dir_follow_the_pins() {
    assert_eq!(
        bundle_url(),
        format!(
            "https://github.com/zbynekdrlik/songplayer/releases/download/{BUNDLE_TAG}/uxplay-bundle.zip"
        )
    );
    assert_eq!(BUNDLE_SHA256.len(), 64);
    assert!(install_dir(Path::new("/t")).ends_with(&BUNDLE_SHA256[..16]));
}

#[test]
fn the_bodys_cap_is_512_mib_and_a_chunk_past_it_is_refused() {
    assert_eq!(MAX_ZIP_BYTES, 512 << 20);
    let mut buf = Vec::new();
    push_chunk(&mut buf, &[1; 6], 10).unwrap();
    push_chunk(&mut buf, &[2; 4], 10).unwrap();
    assert_eq!(buf, [1, 1, 1, 1, 1, 1, 2, 2, 2, 2], "up to the cap exactly");
    let err = push_chunk(&mut buf, &[3], 10).unwrap_err();
    assert_eq!(err, "the UxPlay bundle is over 10 bytes");
    assert_eq!(buf.len(), 10, "a refused chunk is not taken");
    // a first chunk over the cap on its own
    assert!(push_chunk(&mut Vec::new(), &[0; 11], 10).is_err());
}

#[test]
fn the_sum_is_sha256_in_lowercase_hex() {
    let h = sha256_hex(b"abc");
    assert_eq!(h.len(), 64);
    // the standard's test vector, its two ends
    assert_eq!(&h[..16], "ba7816bf8f01cfea");
    assert_eq!(&h[48..], "b410ff61f20015ad");
}
