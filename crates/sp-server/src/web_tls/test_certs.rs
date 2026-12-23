//! Test certificates (fohmixer's `tls::test_certs`): a test CA, the leaf
//! certificates and CSRs it signs, and a TLS client that trusts only it, so
//! a finished handshake proves which certificate was served.

use std::net::SocketAddr;
use std::sync::Arc;

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls;

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};

use super::cert::{CertInfo, Pem, checked};

pub const DAY: i64 = 86_400;

/// Unix seconds.
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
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

    /// A leaf for `names` valid until `not_after` (Unix seconds): its chain
    /// PEM and its key PEM.
    pub fn leaf(&self, names: &[&str], not_after: i64) -> (String, String) {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let mut params = CertificateParams::new(names).unwrap();
        let at = |secs| time::OffsetDateTime::from_unix_timestamp(secs).unwrap();
        params.not_before = at(not_after.min(now()) - 100 * DAY);
        params.not_after = at(not_after);
        let key = KeyPair::generate().unwrap();
        let cert = params.signed_by(&key, &self.issuer).unwrap();
        (cert.pem(), key.serialize_pem())
    }

    /// A checked pair for `name` with `days` left.
    pub fn pair(&self, name: &str, days: i64) -> Pem {
        let (chain, key) = self.leaf(&[name], now() + days * DAY);
        checked(format!("{chain}\n{key}"), name).unwrap()
    }

    /// Signs a CSR (DER) as a CA would: a certificate of `days`, when the CSR
    /// is well formed and asks for exactly `name`.
    pub fn sign_csr(&self, der: &[u8], name: &str, days: i64) -> Result<String, String> {
        let mut csr = rcgen::CertificateSigningRequestParams::from_der(&der.into())
            .map_err(|e| format!("bad CSR: {e}"))?;
        let names: Vec<String> = csr
            .params
            .subject_alt_names
            .iter()
            .map(|san| match san {
                rcgen::SanType::DnsName(dns) => dns.as_str().to_string(),
                other => format!("{other:?}"),
            })
            .collect();
        if names != [name] {
            return Err(format!("the CSR asks for {names:?}, not {name}"));
        }
        csr.params.not_after =
            time::OffsetDateTime::from_unix_timestamp(now() + days * DAY).unwrap();
        let cert = csr.signed_by(&self.issuer).map_err(|e| e.to_string())?;
        Ok(cert.pem())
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

/// What the certificate the server at `addr` presents for `name` covers and
/// until when, or why the handshake failed (a certificate of another CA or
/// another name, none).
pub async fn handshake(addr: SocketAddr, name: &str, ca_pem: &str) -> Result<CertInfo, String> {
    let stream = connect(addr, name, ca_pem).await?;
    let leaf = stream.get_ref().1.peer_certificates().unwrap()[0].clone();
    let pem = format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &leaf)
    );
    super::cert::cert_info(&pem)
}
