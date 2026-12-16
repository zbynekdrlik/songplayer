//! #364: the UxPlay bundle — downloaded once into the tools dir from this
//! repo's own GitHub release (`.github/workflows/uxplay-build.yml`), checked
//! against its pinned sha256 before anything is unpacked, unpacked into a
//! directory named after the pin. A new build is one change of the two
//! constants. The same shape as the managed Deno (`downloader/tools.rs`).

use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::child::Bundle;

/// The release the bundle is published under.
pub const BUNDLE_TAG: &str = "uxplay-90adc43-422320ba";
/// The zip's sha256 (lowercase hex).
pub const BUNDLE_SHA256: &str = "422320ba61c6833633724a3abfdfd61b729274363a0566cea4a3639ce35ec22c";
/// The zip's largest accepted size, bytes (512 MiB).
pub const MAX_ZIP_BYTES: u64 = 536_870_912;
/// The download's bounds: to connect, and for the whole zip.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(900);
/// Marks a whole unpack (written last).
const COMPLETE: &str = ".complete";

pub fn bundle_url() -> String {
    format!(
        "https://github.com/zbynekdrlik/songplayer/releases/download/{BUNDLE_TAG}/uxplay-bundle.zip"
    )
}

/// `<tools>/uxplay/<first 16 of the sha>`; the bundle is its `uxplay/`.
pub fn install_dir(tools_dir: &Path) -> PathBuf {
    tools_dir.join("uxplay").join(&BUNDLE_SHA256[..16])
}

/// The bundle when a whole unpack is on disk.
pub fn installed(tools_dir: &Path) -> Option<Bundle> {
    let dir = install_dir(tools_dir);
    dir.join(COMPLETE).is_file().then(|| Bundle {
        root: dir.join("uxplay"),
    })
}

/// The lowercase hex sha256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Check `zip` against the pin and unpack it into `dir` (made afresh): every
/// entry must stay inside it (`enclosed_name`), the marker is written last.
pub fn unpack(zip: &[u8], want_sha256: &str, dir: &Path) -> Result<Bundle, String> {
    let got = sha256_hex(zip);
    if got != want_sha256 {
        return Err(format!(
            "the UxPlay bundle's sha256 is {got}, not the pinned {want_sha256}"
        ));
    }
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("clearing {}: {e}", dir.display()))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("making {}: {e}", dir.display()))?;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip))
        .map_err(|e| format!("the UxPlay bundle is no zip: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("zip entry {i}: {e}"))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(format!("zip entry {i} would land outside the bundle"));
        };
        let out = dir.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| format!("making {}: {e}", out.display()))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("making {}: {e}", parent.display()))?;
        }
        let mut data = Vec::new();
        entry
            .read_to_end(&mut data)
            .map_err(|e| format!("reading {}: {e}", out.display()))?;
        std::fs::write(&out, data).map_err(|e| format!("writing {}: {e}", out.display()))?;
    }
    let bundle = Bundle {
        root: dir.join("uxplay"),
    };
    if !bundle.exe().is_file() {
        return Err("the UxPlay bundle holds no uxplay/bin/uxplay.exe".to_string());
    }
    std::fs::write(dir.join(COMPLETE), want_sha256)
        .map_err(|e| format!("marking the bundle: {e}"))?;
    Ok(bundle)
}

/// Take one downloaded `chunk` into `buf`, refusing a zip that grows over
/// `cap` bytes.
pub fn push_chunk(buf: &mut Vec<u8>, chunk: &[u8], cap: u64) -> Result<(), String> {
    if buf.len() as u64 + chunk.len() as u64 > cap {
        return Err(format!("the UxPlay bundle is over {cap} bytes"));
    }
    buf.extend_from_slice(chunk);
    Ok(())
}

/// The installed bundle, or download, check and unpack it.
#[cfg_attr(test, mutants::skip)]
pub async fn ensure(tools_dir: &Path) -> Result<Bundle, String> {
    if let Some(b) = installed(tools_dir) {
        return Ok(b);
    }
    let url = bundle_url();
    tracing::info!(%url, "airplay: downloading the UxPlay bundle");
    let client = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .map_err(|e| format!("making the download client: {e}"))?;
    let mut resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("downloading {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("downloading {url}: HTTP {}", resp.status()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("downloading {url}: {e}"))?
    {
        push_chunk(&mut bytes, &chunk, MAX_ZIP_BYTES)?;
    }
    let dir = install_dir(tools_dir);
    let bundle = tokio::task::spawn_blocking(move || unpack(&bytes, BUNDLE_SHA256, &dir))
        .await
        .map_err(|e| format!("unpacking the UxPlay bundle: {e}"))??;
    tracing::info!(root = %bundle.root.display(), "airplay: the UxPlay bundle is installed");
    Ok(bundle)
}

#[cfg(test)]
#[path = "bundle_tests.rs"]
mod tests;
