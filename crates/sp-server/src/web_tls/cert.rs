//! #404/#427: the certificate of the node's name is `wstack-https`'s: it gets
//! it from Let's Encrypt, renews it and stores it. Here is only what lies
//! between it and this node: where it is stored, the token out of the
//! settings, the certificate of SongPlayer 1.1 and older, and the slot a
//! handshake takes the present one from.
//!
//! `<data dir>/tls/` holds the token, `<data dir>/tls/<name>/` the
//! certificate with its key and the account, each sealed for the Windows user
//! SongPlayer runs as. Every function on the store waits for the disk: call
//! them on a blocking thread.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};

use tokio_rustls::rustls;

use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use wstack_https::{Certificate, Kept, Store, Token};

/// The store's folder inside the data folder.
const TLS_DIR: &str = "tls";
/// The certificate's file in wstack's store.
const STORED_CERT_FILE: &str = "certificate.sealed";
/// The files of SongPlayer 1.1 and older in a name's folder.
const OLD_CERT_FILE: &str = "certificate.pem";
const OLD_ACCOUNT_FILE: &str = "account.json";

/// The store of `name` (a checked host name: it is a folder's name) in the
/// data folder.
pub fn store(data_dir: &Path, name: &str) -> Store {
    Store::new(&data_dir.join(TLS_DIR)).also(name)
}

/// Puts the token of the settings into the store, or takes it away.
pub fn put_token(store: &Store, token: Option<&str>) -> Result<(), String> {
    match token {
        Some(token) => store.keep_token(&Token::parse(token)?),
        None => store.forget_token(),
    }
}

/// Takes the token off the disk, whatever the name is.
pub fn forget_token(data_dir: &Path) -> Result<(), String> {
    Store::new(&data_dir.join(TLS_DIR)).forget_token()
}

fn remove(file: &Path) -> Result<(), String> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("{}: {e}", file.display())),
        _ => Ok(()),
    }
}

/// Why something of an older SongPlayer stays on the disk.
#[derive(Debug, PartialEq, Eq)]
pub struct Stays {
    pub why: String,
    /// It can be the only good certificate: none is to be asked for in its
    /// place.
    pub waits: bool,
}

/// Something stays that nothing waits for.
fn stays(why: String) -> Stays {
    Stays { why, waits: false }
}

/// Moves the certificate an older SongPlayer stored for `name` into `store`;
/// whether it did. Its files go only once it is stored; one that cannot be
/// used is an error and stays. A good one stored since then (the older could
/// not be deleted the last time) is the newer one: only the older files go.
pub fn carry_over(data_dir: &Path, name: &str, store: &Store) -> Result<bool, Stays> {
    let folder = data_dir.join(TLS_DIR).join(name);
    let file = folder.join(OLD_CERT_FILE);
    let told = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
    let stored = || matches!(store.certificate(name), Ok(Some(_)));
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        // Bytes that are no text never become a certificate.
        Err(e) => {
            return Err(Stays {
                why: told(&e),
                waits: e.kind() != ErrorKind::InvalidData && file.is_file() && !stored(),
            });
        }
    };
    let old = Certificate::read(text, name).map_err(|e| stays(told(&e)))?;
    let moves = !(written_later(&folder.join(STORED_CERT_FILE), &file) && stored());
    if moves {
        store.keep_certificate(&old).map_err(|why| Stays {
            why,
            waits: !stored(),
        })?;
    }
    remove(&file).map_err(stays)?;
    remove(&folder.join(OLD_ACCOUNT_FILE)).map_err(stays)?;
    Ok(moves)
}

/// Whether the file `a` is there and was written after `b`.
fn written_later(a: &Path, b: &Path) -> bool {
    let written = |file: &Path| {
        let about = std::fs::metadata(file).ok().filter(|m| m.is_file())?;
        about.modified().ok()
    };
    written(a).is_some_and(|a| written(b).is_none_or(|b| a > b))
}

/// The certificate new connections get. The present `keep` can be replaced
/// (another token) while the port stays open.
#[derive(Debug, Default)]
pub struct Slot(RwLock<Option<Kept>>);

impl Slot {
    /// `kept` from the next connection on; the one before ends. With none, a
    /// handshake is refused at once.
    pub fn set(&self, kept: Option<Kept>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = kept;
    }
}

impl ResolvesServerCert for Slot {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let kept = self.0.read().unwrap_or_else(PoisonError::into_inner);
        kept.as_ref().and_then(|kept| kept.resolve(hello))
    }
}

#[cfg(test)]
#[path = "cert_tests.rs"]
mod tests;
