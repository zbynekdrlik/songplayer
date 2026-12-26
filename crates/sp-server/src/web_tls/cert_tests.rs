use super::*;
use crate::web_tls::test_certs::TestCa;

const NAME: &str = "sp.example.org";

/// `<data dir>/tls/<name>` with the two files of an older SongPlayer.
fn older(dir: &Path, cert: &str) -> std::path::PathBuf {
    let folder = dir.join("tls").join(NAME);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("certificate.pem"), cert).unwrap();
    std::fs::write(folder.join("account.json"), "{}").unwrap();
    folder
}

#[test]
fn the_older_certificate_is_moved_and_its_open_files_are_gone() {
    let dir = tempfile::tempdir().unwrap();
    let pair = TestCa::make().pair(NAME, 80);
    let folder = older(dir.path(), &pair.text);
    let store = store(dir.path(), NAME);
    assert_eq!(carry_over(dir.path(), NAME, &store), Ok(true));
    assert!(store.certificate(NAME).unwrap().is_some());
    assert!(!folder.join("certificate.pem").exists(), "its key is in it");
    assert!(!folder.join("account.json").exists());
    // At the next start there is nothing to move, and nothing is lost.
    assert_eq!(carry_over(dir.path(), NAME, &store), Ok(false));
    assert!(store.certificate(NAME).unwrap().is_some());
}

#[test]
fn an_older_certificate_that_cannot_be_used_is_told_and_stays() {
    let dir = tempfile::tempdir().unwrap();
    let foreign = TestCa::make().pair("other.example.org", 80);
    let folder = older(dir.path(), &foreign.text);
    let store = store(dir.path(), NAME);
    let why = carry_over(dir.path(), NAME, &store).unwrap_err();
    assert!(why.contains("certificate.pem: "), "{why}");
    assert!(why.ends_with(&format!("not for {NAME}")), "{why}");
    assert!(folder.join("certificate.pem").exists());
    assert!(folder.join("account.json").exists());
    assert!(store.certificate(NAME).unwrap().is_none());
    // Not even a file.
    std::fs::remove_file(folder.join("certificate.pem")).unwrap();
    std::fs::create_dir(folder.join("certificate.pem")).unwrap();
    let why = carry_over(dir.path(), NAME, &store).unwrap_err();
    assert!(why.contains("certificate.pem: "), "{why}");
}

#[test]
fn the_token_goes_into_the_store_and_away_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), NAME);
    put_token(&store, None).unwrap();
    assert!(!dir.path().join("tls").exists(), "nothing to take away");
    let text = "t".repeat(40);
    let kept = Ok(Some(Token::parse(&text).unwrap()));
    put_token(&store, Some(&text)).unwrap();
    assert_eq!(store.token(), kept);
    let why = put_token(&store, Some("short")).unwrap_err();
    assert!(!why.contains("short"), "{why}");
    assert_eq!(store.token(), kept);
    put_token(&store, None).unwrap();
    assert_eq!(store.token(), Ok(None));
}
