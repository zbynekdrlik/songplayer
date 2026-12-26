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

/// An older file that could not be deleted never puts back what was renewed
/// since; one written later (SongPlayer 1.1 ran again) is the newer one.
#[test]
fn of_two_certificates_the_one_written_last_counts() {
    let dir = tempfile::tempdir().unwrap();
    let ca = TestCa::make();
    let folder = older(dir.path(), &ca.pair(NAME, 20).text);
    let renewed = ca.stored(dir.path(), NAME, 80);
    let store = store(dir.path(), NAME);
    let end = |store: &Store| format!("{:?}", store.certificate(NAME).unwrap().unwrap());
    let written = |file: &str, ago: u64| {
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(ago);
        let open = std::fs::File::options().write(true).open(folder.join(file));
        open.unwrap().set_modified(at).unwrap();
    };
    written("certificate.pem", 900);
    written("certificate.sealed", 60);
    assert_eq!(carry_over(dir.path(), NAME, &store), Ok(false));
    let until = renewed.not_after.to_string();
    assert!(end(&store).contains(&until), "{}", end(&store));
    assert!(!folder.join("certificate.pem").exists(), "its key is in it");
    // SongPlayer 1.1 asked for one of its own in the meantime.
    let later = ca.pair(NAME, 85);
    older(dir.path(), &later.text);
    written("certificate.pem", 5);
    assert_eq!(carry_over(dir.path(), NAME, &store), Ok(true));
    assert!(end(&store).contains(&later.not_after.to_string()));
}

/// Written in the same instant, neither is the later one: the older
/// SongPlayer's is moved.
#[test]
fn a_certificate_stored_in_the_same_instant_is_no_later_one() {
    let dir = tempfile::tempdir().unwrap();
    let ca = TestCa::make();
    let folder = older(dir.path(), &ca.pair(NAME, 80).text);
    ca.stored(dir.path(), NAME, 20);
    let at = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    for file in ["certificate.pem", "certificate.sealed"] {
        let open = std::fs::File::options().write(true).open(folder.join(file));
        open.unwrap().set_modified(at).unwrap();
    }
    let store = store(dir.path(), NAME);
    assert_eq!(carry_over(dir.path(), NAME, &store), Ok(true));
}

#[test]
fn an_older_account_may_be_missing_but_one_that_stays_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let pair = TestCa::make().pair(NAME, 80);
    let folder = older(dir.path(), &pair.text);
    std::fs::remove_file(folder.join("account.json")).unwrap();
    let store = store(dir.path(), NAME);
    assert_eq!(carry_over(dir.path(), NAME, &store), Ok(true));
    // A folder in its place cannot be deleted as a file.
    older(dir.path(), &pair.text);
    std::fs::remove_file(folder.join("account.json")).unwrap();
    std::fs::create_dir(folder.join("account.json")).unwrap();
    let why = carry_over(dir.path(), NAME, &store).unwrap_err().why;
    assert!(why.contains("account.json: "), "{why}");
}

/// A stored one that cannot be opened never costs the only good one.
#[test]
fn a_later_certificate_that_cannot_be_opened_does_not_count() {
    let dir = tempfile::tempdir().unwrap();
    let folder = older(dir.path(), &TestCa::make().pair(NAME, 80).text);
    std::fs::write(folder.join("certificate.sealed"), "damaged").unwrap();
    let store = store(dir.path(), NAME);
    assert_eq!(carry_over(dir.path(), NAME, &store), Ok(true));
    assert!(store.certificate(NAME).unwrap().is_some());
}

/// Whether an older one that stays is waited for: only while nothing else can
/// be served.
#[cfg(unix)]
#[test]
fn an_older_certificate_is_waited_for_only_with_none_stored() {
    use std::os::unix::fs::PermissionsExt as _;
    let may = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let dir = tempfile::tempdir().unwrap();
    let ca = TestCa::make();
    let folder = older(dir.path(), &ca.pair(NAME, 80).text);
    let file = folder.join("certificate.pem");
    let store = store(dir.path(), NAME);
    let waits = || carry_over(dir.path(), NAME, &store).unwrap_err().waits;
    // It cannot be read now.
    may(&file, 0o000);
    assert!(waits());
    // It can be, but the new one cannot be written.
    may(&file, 0o600);
    may(&folder, 0o500);
    assert!(waits());
    // The same two with a good one stored before it.
    may(&folder, 0o700);
    ca.stored(dir.path(), NAME, 20);
    older(dir.path(), &ca.pair(NAME, 80).text);
    let stored = std::fs::File::options()
        .write(true)
        .open(folder.join("certificate.sealed"));
    let before = std::time::SystemTime::now() - std::time::Duration::from_secs(900);
    stored.unwrap().set_modified(before).unwrap();
    may(&folder, 0o500);
    assert!(!waits());
    may(&file, 0o000);
    assert!(!waits());
    may(&folder, 0o700);
}

#[test]
fn an_older_certificate_that_cannot_be_used_is_told_and_stays() {
    let dir = tempfile::tempdir().unwrap();
    let foreign = TestCa::make().pair("other.example.org", 80);
    let folder = older(dir.path(), &foreign.text);
    let store = store(dir.path(), NAME);
    let why = carry_over(dir.path(), NAME, &store).unwrap_err().why;
    assert!(why.contains("certificate.pem: "), "{why}");
    assert!(why.ends_with(&format!("not for {NAME}")), "{why}");
    assert!(folder.join("certificate.pem").exists());
    assert!(folder.join("account.json").exists());
    assert!(store.certificate(NAME).unwrap().is_none());
    // Not even a file.
    std::fs::remove_file(folder.join("certificate.pem")).unwrap();
    std::fs::create_dir(folder.join("certificate.pem")).unwrap();
    let why = carry_over(dir.path(), NAME, &store).unwrap_err().why;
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
