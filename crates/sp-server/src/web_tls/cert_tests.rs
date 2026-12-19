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
    assert_eq!(info(30 * DAY).days_left(at), 30);
    assert_eq!(info(30 * DAY - 1).days_left(at), 29);
    assert_eq!(info(-1).days_left(at), -1);
}

#[test]
fn only_a_pair_that_goes_together_and_covers_the_name_is_taken() {
    let ca = TestCa::make();
    let (chain, key) = ca.leaf(&[NAME], now() + 90 * DAY);
    let (_, other_key) = ca.leaf(&[NAME], now() + 90 * DAY);
    let error = certified_key(&format!("{chain}{other_key}")).unwrap_err();
    assert!(
        error.starts_with("the certificate and the key do not go together"),
        "{error}"
    );
    let error = certified_key(&chain).unwrap_err();
    assert!(
        error.starts_with("the private key does not parse"),
        "{error}"
    );
    assert_eq!(
        certified_key(&key).unwrap_err(),
        "the chain holds no certificate"
    );
    let text = format!("{chain}{}\n{key}", ca.pem);
    let pem = checked(text.clone(), NAME).unwrap();
    assert_eq!(pem.info.names, vec![NAME]);
    assert_eq!(
        certified_key(&pem.text).unwrap().cert.len(),
        2,
        "the whole chain is served"
    );
    assert_eq!(
        checked(text, "other.example.org").unwrap_err(),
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
    let mut pem = ca.pair(NAME, 90);
    served.set(&pem).unwrap();
    let before = served.0.read().unwrap().clone().unwrap();
    pem.text = ca.leaf(&[NAME], now() + 90 * DAY).0;
    assert!(served.set(&pem).is_err(), "a chain without its key");
    let after = served.0.read().unwrap().clone().unwrap();
    assert!(Arc::ptr_eq(&before, &after));
}

#[test]
fn the_configuration_speaks_http_1_1_only() {
    let config = server_config(Arc::default());
    assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
}

#[tokio::test]
async fn the_store_saves_and_loads_a_checked_pair_in_the_names_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let store = CertStore::new(dir.path(), NAME);
    assert_eq!(store.load(NAME).await, Ok(None));
    let ca = TestCa::make();
    let pem = ca.pair(NAME, 90);
    store.save(&pem).await.unwrap();
    let folder = dir.path().join("tls").join(NAME);
    assert_eq!(store.cert_path(), folder.join("certificate.pem"));
    assert_eq!(store.account_path(), folder.join("account.json"));
    assert_eq!(store.load(NAME).await, Ok(Some(pem)));
    // A renewal replaces it and leaves no other file behind.
    let renewed = ca.pair(NAME, 91);
    store.save(&renewed).await.unwrap();
    assert_eq!(store.load(NAME).await, Ok(Some(renewed.clone())));
    let files: Vec<String> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(files, ["certificate.pem"], "chain and key are one file");
    // Another name's folder holds nothing of it.
    let other = CertStore::new(dir.path(), "other.example.org");
    assert_eq!(other.load("other.example.org").await, Ok(None));
    // A pair for another name is refused, not served.
    other.save(&renewed).await.unwrap();
    let error = other.load("other.example.org").await.unwrap_err();
    assert!(error.contains("not other.example.org"), "{error}");
    // An unreadable file: an error, never "none stored".
    std::fs::remove_file(store.cert_path()).unwrap();
    std::fs::create_dir(store.cert_path()).unwrap();
    let error = store.load(NAME).await.unwrap_err();
    assert!(error.starts_with("reading "), "{error}");
}

/// A renewal that cannot be stored must not cost the good pair: the next
/// start still has a certificate to serve.
#[tokio::test]
async fn a_failed_save_leaves_the_stored_pair_whole() {
    let dir = tempfile::tempdir().unwrap();
    let store = CertStore::new(dir.path(), NAME);
    let ca = TestCa::make();
    let old = ca.pair(NAME, 20);
    store.save(&old).await.unwrap();
    // The new file's own place is taken: nothing can be written.
    let blocker = store.cert_path().with_extension("new");
    std::fs::create_dir(&blocker).unwrap();
    assert!(store.save(&ca.pair(NAME, 90)).await.is_err());
    assert_eq!(store.load(NAME).await, Ok(Some(old)));
    std::fs::remove_dir(&blocker).unwrap();
    let new = ca.pair(NAME, 90);
    store.save(&new).await.unwrap();
    assert_eq!(store.load(NAME).await, Ok(Some(new)));
}

#[tokio::test]
async fn the_disk_is_never_waited_for_on_an_async_thread() {
    let here = std::thread::current().id();
    let there = on_disk(|| Ok(std::thread::current().id())).await.unwrap();
    assert_ne!(here, there);
    let error = on_disk::<()>(|| Err(io::Error::other("full")))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "full");
}

#[tokio::test]
async fn the_account_is_kept_beside_the_certificate() {
    let dir = tempfile::tempdir().unwrap();
    let store = CertStore::new(dir.path(), NAME);
    assert_eq!(store.account().await.unwrap(), None);
    store.save_account(b"{\"a\":1}".to_vec()).await.unwrap();
    assert_eq!(store.account().await.unwrap().as_deref(), Some("{\"a\":1}"));
    assert_eq!(
        store.load(NAME).await,
        Ok(None),
        "an account is no certificate"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_key_and_the_account_are_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let store = CertStore::new(dir.path(), NAME);
    store.save(&TestCa::make().pair(NAME, 90)).await.unwrap();
    store.save_account(b"{}".to_vec()).await.unwrap();
    for path in [store.cert_path(), store.account_path()] {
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
