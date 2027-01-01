//! Test certificates: a test CA, the certificates it signs, and a TLS client
//! that trusts only it, so a finished handshake proves which certificate was
//! served.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls;
use wstack_https::Certificate;

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};

pub const DAY: i64 = 86_400;

/// Unix seconds.
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A certificate for one name: the text with its key, and what tells it from
/// any other.
pub struct Pair {
    pub text: String,
    pub der: Vec<u8>,
    pub not_after: i64,
}

/// A test CA.
pub struct TestCa {
    pub pem: String,
    issuer: Issuer<'static, KeyPair>,
}

impl TestCa {
    pub fn make() -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(DnType::CommonName, "SongPlayer test CA");
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let key = KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        Self {
            pem: cert.pem(),
            issuer: Issuer::new(params, key),
        }
    }

    /// A certificate for `name` with `days` left.
    pub fn pair(&self, name: &str, days: i64) -> Pair {
        let not_after = now() + days * DAY;
        let mut params = CertificateParams::new(vec![name.to_string()]).unwrap();
        let at = |secs| time::OffsetDateTime::from_unix_timestamp(secs).unwrap();
        params.not_before = at(not_after.min(now()) - 100 * DAY);
        params.not_after = at(not_after);
        let key = KeyPair::generate().unwrap();
        let cert = params.signed_by(&key, &self.issuer).unwrap();
        Pair {
            text: format!("{}\n{}", cert.pem(), key.serialize_pem()),
            der: cert.der().to_vec(),
            not_after,
        }
    }

    /// The same, stored in the data folder as wstack stores it.
    pub fn stored(&self, data_dir: &Path, name: &str, days: i64) -> Pair {
        let pair = self.pair(name, days);
        let read = Certificate::read(pair.text.clone(), name).unwrap();
        super::cert::store(data_dir, name)
            .keep_certificate(&read)
            .unwrap();
        pair
    }
}

/// A TLS connection to `addr` for `name` (SNI) that trusts only the CA
/// `ca_pem`, once its handshake is done.
pub async fn connect(
    addr: SocketAddr,
    name: &str,
    ca_pem: &str,
) -> Result<TlsStream<TcpStream>, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(ca_pem.as_bytes()).unwrap())
        .unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tcp = TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
    let server = ServerName::try_from(name.to_string()).unwrap();
    tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(server, tcp)
        .await
        .map_err(|e| e.to_string())
}

/// The certificate the server at `addr` presents for `name`, or why the
/// handshake failed (a certificate of another CA or another name, none).
pub async fn handshake(addr: SocketAddr, name: &str, ca_pem: &str) -> Result<Vec<u8>, String> {
    let stream = connect(addr, name, ca_pem).await?;
    Ok(stream.get_ref().1.peer_certificates().unwrap()[0].to_vec())
}

/// An address nobody listens at. Each call has an IP of its own in 127.0.0.0/8, so no other test
/// takes the port meanwhile.
pub fn free_addr() -> SocketAddr {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let (pid, next) = (std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let ip = Ipv4Addr::new(127, (pid >> 8) as u8 | 1, pid as u8, next as u8);
    let free = std::net::TcpListener::bind((ip, 0)).unwrap();
    free.local_addr().unwrap()
}
