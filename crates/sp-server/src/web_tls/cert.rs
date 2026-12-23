//! #404: the certificate of the node's public name: its store in the data
//! folder, what it covers and until when, when its renewal is due, and the
//! slot the TLS listener serves it from ([`ServedCert`]: a new one is swapped
//! in place, open connections untouched). Ported from fohmixer's `tls.rs`.
//!
//! `<data dir>/tls/<name>/` holds `certificate.pem` (the chain, the
//! certificate first, then its key) and `account.json` (the ACME account,
//! `acme.rs`). The chain and its key are ONE file, replaced whole, so a save
//! that fails at any point leaves the old pair as it was: two files could end
//! as a new key beside the old chain. They are guarded as the database next
//! to them, which holds every other secret of the node; owner-only on Unix.
//! Never in a log, never on the API.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use tokio_rustls::rustls;

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;

/// The store's folder inside the data folder.
const TLS_DIR: &str = "tls";
const CERT_FILE: &str = "certificate.pem";
const ACCOUNT_FILE: &str = "account.json";
/// A certificate is renewed when it has less than this left: 30 days.
pub const RENEW_BEFORE_SECS: i64 = 30 * 24 * 60 * 60;

/// What a certificate covers and until when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertInfo {
    /// Its DNS names (subject alternative names).
    pub names: Vec<String>,
    /// Its end of validity (Unix seconds).
    pub not_after: i64,
}

impl CertInfo {
    /// Whether it names `name` (exactly; DNS names compare without case).
    pub fn covers(&self, name: &str) -> bool {
        self.names.iter().any(|n| n.eq_ignore_ascii_case(name))
    }

    /// Whole days left at `now` (negative once expired).
    pub fn days_left(&self, now: i64) -> i64 {
        (self.not_after - now).div_euclid(24 * 60 * 60)
    }

    /// Whether it is due for renewal at `now`.
    pub fn renewal_due(&self, now: i64) -> bool {
        self.not_after - now < RENEW_BEFORE_SECS
    }
}

/// A chain and its key as one PEM text, and what the certificate covers.
#[derive(Clone, PartialEq, Eq)]
pub struct Pem {
    pub text: String,
    pub info: CertInfo,
}

/// Never the key.
impl std::fmt::Debug for Pem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pem")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

/// The certificates in `chain`, in order (a key beside them is skipped).
fn chain_ders(chain: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(chain.as_bytes())
        .collect::<Result<_, _>>()
        .map_err(|e| format!("the chain does not parse: {e}"))?;
    if certs.is_empty() {
        return Err("the chain holds no certificate".to_string());
    }
    Ok(certs)
}

/// What the chain's first certificate covers and until when.
pub fn cert_info(chain: &str) -> Result<CertInfo, String> {
    let certs = chain_ders(chain)?;
    let (_, cert) = x509_parser::parse_x509_certificate(&certs[0])
        .map_err(|e| format!("the certificate does not parse: {e}"))?;
    let names = cert
        .subject_alternative_name()
        .map_err(|e| format!("the certificate's names do not parse: {e}"))?
        .map(|san| {
            san.value
                .general_names
                .iter()
                .filter_map(|name| match name {
                    x509_parser::extensions::GeneralName::DNSName(dns) => Some(dns.to_string()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(CertInfo {
        names,
        not_after: cert.validity().not_after.timestamp(),
    })
}

/// The chain and key in `text` as rustls serves them, on ring: a key that is
/// not the certificate's is an error.
pub fn certified_key(text: &str) -> Result<Arc<CertifiedKey>, String> {
    let certs = chain_ders(text)?;
    let key = PrivateKeyDer::from_pem_slice(text.as_bytes())
        .map_err(|e| format!("the private key does not parse: {e}"))?;
    CertifiedKey::from_der(certs, key, &rustls::crypto::ring::default_provider())
        .map(Arc::new)
        .map_err(|e| format!("the certificate and the key do not go together: {e}"))
}

/// The checked chain and key of `text`: they parse, go together, and cover
/// `name`.
pub fn checked(text: String, name: &str) -> Result<Pem, String> {
    certified_key(&text)?;
    let info = cert_info(&text)?;
    if !info.covers(name) {
        return Err(format!(
            "the certificate names {:?}, not {name}",
            info.names
        ));
    }
    Ok(Pem { text, info })
}

/// The certificate new connections get, whatever name they ask for; none
/// before the first one (the handshake is then refused at once).
#[derive(Debug, Default)]
pub struct ServedCert(RwLock<Option<Arc<CertifiedKey>>>);

impl ServedCert {
    /// Serve `pem` from the next connection on.
    pub fn set(&self, pem: &Pem) -> Result<(), String> {
        let key = certified_key(&pem.text)?;
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(key);
        Ok(())
    }
}

impl ResolvesServerCert for ServedCert {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The TLS configuration that serves `certs`: rustls on ring, TLS 1.2 and
/// 1.3, HTTP/1.1 only (a WebSocket is an HTTP/1.1 upgrade).
pub fn server_config(certs: Arc<ServedCert>) -> Arc<rustls::ServerConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring offers the default protocol versions")
        .with_no_client_auth()
        .with_cert_resolver(certs);
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(config)
}

/// Replace `path` whole with `data`: a new file next to it (owner-only on
/// Unix), then a rename, so a crash never leaves half a file.
fn replace_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&new)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&new, path)
}

/// The file's text, `None` when there is no such file.
fn read_optional(path: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Runs `work` on a blocking thread: flushing a file to the disk can take
/// long, and the async threads also serve the playback's API.
async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let done = tokio::task::spawn_blocking(work).await;
    done.unwrap_or_else(|e| Err(io::Error::other(e)))
}

/// `<data dir>/tls/<name>/`.
#[derive(Debug, Clone)]
pub struct CertStore {
    dir: PathBuf,
}

impl CertStore {
    /// The store of `name` (a checked host name: it is a folder's name) in
    /// the data folder `data_dir`.
    pub fn new(data_dir: &Path, name: &str) -> Self {
        Self {
            dir: data_dir.join(TLS_DIR).join(name),
        }
    }

    pub fn cert_path(&self) -> PathBuf {
        self.dir.join(CERT_FILE)
    }

    pub fn account_path(&self) -> PathBuf {
        self.dir.join(ACCOUNT_FILE)
    }

    /// The stored chain and key for `name`: `Ok(None)` when there is none,
    /// an error when the file cannot be read, does not parse, or holds a pair
    /// that does not go together or does not cover `name`.
    pub async fn load(&self, name: &str) -> Result<Option<Pem>, String> {
        let path = self.cert_path();
        let shown = path.display().to_string();
        let text = on_disk(move || read_optional(&path))
            .await
            .map_err(|e| format!("reading {shown}: {e}"))?;
        text.map(|text| checked(text, name)).transpose()
    }

    /// Stores a checked chain and key, whole or not at all: a save that fails
    /// leaves the stored pair as it was.
    pub async fn save(&self, pem: &Pem) -> io::Result<()> {
        self.replace(self.cert_path(), pem.text.clone().into_bytes())
            .await
    }

    /// The stored ACME account's JSON.
    pub async fn account(&self) -> io::Result<Option<String>> {
        let path = self.account_path();
        on_disk(move || read_optional(&path)).await
    }

    /// Stores the ACME account's JSON.
    pub async fn save_account(&self, json: Vec<u8>) -> io::Result<()> {
        self.replace(self.account_path(), json).await
    }

    async fn replace(&self, path: PathBuf, data: Vec<u8>) -> io::Result<()> {
        let dir = self.dir.clone();
        on_disk(move || {
            std::fs::create_dir_all(&dir)?;
            replace_private(&path, &data)
        })
        .await
    }
}

#[cfg(test)]
#[path = "cert_tests.rs"]
mod tests;
