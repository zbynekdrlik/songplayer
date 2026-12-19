use super::super::test_certs::{DAY, TestCa, now};
use super::*;

const NAME: &str = "sp.example.org";

#[test]
fn the_info_names_the_certificate_and_its_end() {
    let ca = TestCa::make();
    let end = now() + 90 * DAY;
    let (chain, _) = ca.leaf(&[NAME, "other.example.org"], end);
    let info = cert_info(&chain).unwrap();
    assert_eq!(info.names, vec![NAME, "other.example.org"]);
    assert_eq!(info.not_after, end);
    assert!(info.covers(NAME));
    assert!(info.covers("SP.example.ORG"));
    assert!(!info.covers("example.org"));
    assert!(!info.covers("x.sp.example.org"));
    // The chain's first certificate counts (a leaf, then the CA).
    let with_ca = format!("{chain}{}", ca.pem);
    assert_eq!(cert_info(&with_ca).unwrap(), info);
    assert!(cert_info(&ca.pem).unwrap().names.is_empty());
}

#[test]
fn bad_chains_are_errors() {
    assert_eq!(cert_info("").unwrap_err(), "the chain holds no certificate");
    let begin = "-----BEGIN CERTIFICATE-----";
    let end = "-----END CERTIFICATE-----";
    let error = cert_info(&format!("{begin}\n!!!\n{end}\n")).unwrap_err();
    assert!(error.starts_with("the chain does not parse"), "{error}");
    let error = cert_info(&format!("{begin}\nAAAA\n{end}\n")).unwrap_err();
    assert!(
        error.starts_with("the certificate does not parse"),
        "{error}"
    );
}

#[test]
fn renewal_is_due_under_thirty_days() {
    let info = |left: i64| CertInfo {
        names: vec![],
        not_after: 1_000_000_000 + left,
    };
    let at = 1_000_000_000;
    assert_eq!(RENEW_BEFORE_SECS, 2_592_000);
    assert!(!info(30 * DAY).renewal_due(at));
    assert!(info(30 * DAY - 1).renewal_due(at));
    assert!(info(-DAY).renewal_due(at));
}

#[test]
fn only_a_pair_that_goes_together_and_covers_the_name_is_taken() {
    let ca = TestCa::make();
    let (chain, key) = ca.leaf(&[NAME], now() + 90 * DAY);
    let (_, other_key) = ca.leaf(&[NAME], now() + 90 * DAY);
    let error = certified_key(&chain, &other_key).unwrap_err();
    assert!(
        error.starts_with("the certificate and the key do not go together"),
        "{error}"
    );
    let error = certified_key(&chain, "not a key").unwrap_err();
    assert!(
        error.starts_with("the private key does not parse"),
        "{error}"
    );
    assert!(certified_key("", &key).is_err());
    let pem = checked(chain.clone(), key.clone(), NAME).unwrap();
    assert_eq!(pem.info.names, vec![NAME]);
    assert_eq!(
        checked(chain, key, "other.example.org").unwrap_err(),
        "the certificate names [\"sp.example.org\"], not other.example.org"
    );
    let shown = format!("{pem:?}");
    assert!(!shown.contains("PRIVATE KEY"), "Debug never shows the key");
    assert!(
        shown.starts_with("Pem { info: CertInfo { names: [\"sp.example.org\"]"),
        "{shown}"
    );
}

#[test]
fn a_refused_pair_leaves_the_served_one() {
    let ca = TestCa::make();
    let served = ServedCert::default();
    let mut foreign = ca.pair(NAME, 90);
    served.set(&foreign).unwrap();
    let before = served.0.read().unwrap().clone().unwrap();
    foreign.key = ca.pair(NAME, 90).key;
    assert!(served.set(&foreign).is_err());
    let after = served.0.read().unwrap().clone().unwrap();
    assert!(Arc::ptr_eq(&before, &after));
}

#[test]
fn the_configuration_speaks_http_1_1_only() {
    let config = server_config(Arc::default());
    assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
}

#[test]
fn the_store_saves_and_loads_a_checked_pair_in_the_names_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let store = CertStore::new(dir.path(), NAME);
    assert_eq!(store.load(NAME), Ok(None));
    let ca = TestCa::make();
    let pem = ca.pair(NAME, 90);
    store.save(&pem).unwrap();
    let folder = dir.path().join("tls").join(NAME);
    assert_eq!(store.cert_path(), folder.join("cert.pem"));
    assert_eq!(store.key_path(), folder.join("key.pem"));
    assert_eq!(store.account_path(), folder.join("account.json"));
    assert_eq!(store.load(NAME), Ok(Some(pem)));
    // A renewal replaces both files and leaves no other one behind.
    let renewed = ca.pair(NAME, 91);
    store.save(&renewed).unwrap();
    assert_eq!(store.load(NAME), Ok(Some(renewed.clone())));
    let mut files: Vec<String> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["cert.pem", "key.pem"]);
    // Another name's folder holds nothing of it.
    let other = CertStore::new(dir.path(), "other.example.org");
    assert_eq!(other.load("other.example.org"), Ok(None));
    // A pair for another name is refused, not served.
    other.save(&renewed).unwrap();
    let error = other.load("other.example.org").unwrap_err();
    assert!(error.contains("not other.example.org"), "{error}");
    // Only a chain, no key: nothing stored. An unreadable file: an error.
    std::fs::remove_file(store.key_path()).unwrap();
    assert_eq!(store.load(NAME), Ok(None));
    std::fs::create_dir(store.key_path()).unwrap();
    let error = store.load(NAME).unwrap_err();
    assert!(error.starts_with("reading "), "{error}");
}

#[test]
fn the_account_is_kept_beside_the_certificate() {
    let dir = tempfile::tempdir().unwrap();
    let store = CertStore::new(dir.path(), NAME);
    assert_eq!(store.account().unwrap(), None);
    store.save_account(b"{\"a\":1}").unwrap();
    assert_eq!(store.account().unwrap().as_deref(), Some("{\"a\":1}"));
    assert_eq!(store.load(NAME), Ok(None), "an account is no certificate");
}

#[cfg(unix)]
#[test]
fn the_key_and_the_account_are_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let store = CertStore::new(dir.path(), NAME);
    store.save(&TestCa::make().pair(NAME, 90)).unwrap();
    store.save_account(b"{}").unwrap();
    for path in [store.key_path(), store.account_path()] {
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{}", path.display());
    }
}

/// The installer ships THIRD-PARTY-NOTICES.txt; it must carry the licenses of
/// the crates this module brings into the exe.
#[test]
fn the_installer_notice_carries_the_https_crates_licenses() {
    const NOTICE: &str = include_str!("../../../../src-tauri/resources/THIRD-PARTY-NOTICES.txt");
    for needed in [
        "contains tokio-rustls",
        "Copyright (c) 2017 quininer kel",
        "contains x509-parser",
        "Copyright (c) 2017 Pierre Chifflier",
        "contains rcgen",
        "est31 <MTest31@outlook.com> and contributors",
        "contains instant-acme",
        "Apache License",
        "END OF TERMS AND CONDITIONS",
    ] {
        assert!(NOTICE.contains(needed), "{needed}");
    }
}
