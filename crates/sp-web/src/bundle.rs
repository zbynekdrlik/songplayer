//! OBS's CEF build with H.264 and AAC: downloaded from OBS, checked against
//! its pinned sha256 before anything is unpacked, unpacked into a folder
//! named after the pin. The same shape as the UxPlay bundle
//! (`sp-server/src/screen_share/airplay/bundle.rs`). We do not redistribute
//! it: every PC takes it from OBS.

use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// OBS pins the same file in its public `CMakePresets.json` (read 22.12.2026).
pub const CEF_URL: &str =
    "https://cdn-fastly.obsproject.com/downloads/cef_binary_7871_windows_x64_v2.zip";
pub const CEF_SHA256: &str = "3f120367db3f2314041fef20e67904e5c2c2adf550addbd0e1d2cbbac20a8b9a";
/// The version the build names itself by.
pub const CEF_VERSION: &str = "150.0.30+chromium-150.0.7871.287";
/// CEF's hash over its whole C interface (`CEF_API_HASH_999999` in
/// `include/cef_api_versions.h`): the same in OBS's 150.0.30 and in the
/// 150.0.14 the `cef` crate's bindings were made from (both read 22.12.2026).
pub const CEF_API_HASH: &str = "c63591fb321ac707f8710f296a8ae1ec05a575db";

/// Why there is no CEF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoBundle {
    /// What came is another file than the pinned one; it would be again.
    WrongSum(String),
    Failed(String),
}

impl From<String> for NoBundle {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

impl std::fmt::Display for NoBundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::WrongSum(why) | Self::Failed(why)) = self;
        f.write_str(why)
    }
}

const MAX_ZIP_BYTES: u64 = 536_870_912;
/// For each step of the download (connecting, one read), not for the whole:
/// without the internet it ends after this.
const STALL: std::time::Duration = std::time::Duration::from_secs(60);
/// Marks a whole unpack (written last).
const COMPLETE: &str = ".complete";

/// The host's two own files, next to CEF's: the bootstrap loads the DLL that
/// has its own name, from its own folder.
pub const HOST_EXE: &str = "sp-web-host.exe";
pub const HOST_DLL: &str = "sp-web-host.dll";
const BOOTSTRAP: &str = "bootstrap.exe";

/// `<tools>/cef/<first 16 of the sha>`.
pub fn install_dir(tools_dir: &Path) -> PathBuf {
    tools_dir.join("cef").join(&CEF_SHA256[..16])
}

pub fn installed(tools_dir: &Path) -> Option<PathBuf> {
    let dir = install_dir(tools_dir);
    dir.join(COMPLETE).is_file().then_some(dir)
}

/// Where a file of OBS's zip goes: the libraries and the resources into one
/// folder, as CEF wants them at run time, and the licence. Everything else in
/// the zip (sources, headers, build leftovers) is not needed.
pub fn target_of(entry: &str) -> Option<PathBuf> {
    let path = Path::new(entry);
    let mut parts = path.components();
    let std::path::Component::Normal(top) = parts.next()? else {
        return None;
    };
    let rest = parts.as_path();
    let plain = rest
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    if (top == "Release" || top == "Resources") && plain && rest.file_name().is_some() {
        return Some(rest.to_path_buf());
    }
    (entry == "LICENSE.txt").then(|| PathBuf::from("CEF-LICENSE.txt"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The sha256 of a file, read in pieces.
pub fn sha256_of(path: &Path) -> Result<String, String> {
    let fail = |e| format!("reading {}: {e}", path.display());
    let mut file = std::fs::File::open(path).map_err(fail)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(fail)?;
        if n == 0 {
            return Ok(hex(&hash.finalize()));
        }
        hash.update(&buf[..n]);
    }
}

/// Check `zip` against `want_sha256` and unpack what the host needs into
/// `dir`, made afresh.
pub fn unpack(zip: &Path, want_sha256: &str, dir: &Path) -> Result<(), NoBundle> {
    let got = sha256_of(zip)?;
    if got != want_sha256 {
        let why = format!("the CEF bundle's sha256 is {got}, not the pinned {want_sha256}");
        return Err(NoBundle::WrongSum(why));
    }
    unpack_checked(zip, dir)?;
    std::fs::write(dir.join(COMPLETE), want_sha256)
        .map_err(|e| NoBundle::Failed(format!("marking the bundle: {e}")))
}

fn unpack_checked(zip: &Path, dir: &Path) -> Result<(), String> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("clearing {}: {e}", dir.display()))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("making {}: {e}", dir.display()))?;
    let file = std::fs::File::open(zip).map_err(|e| format!("{}: {e}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| format!("the CEF bundle is no zip: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("zip entry {i}: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(|e| format!("zip entry {i}: {e}"))?;
        let Some(rel) = target_of(&name.replace('\\', "/")) else {
            continue;
        };
        let out = dir.join(rel);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("making {}: {e}", parent.display()))?;
        }
        let mut to =
            std::fs::File::create(&out).map_err(|e| format!("making {}: {e}", out.display()))?;
        std::io::copy(&mut entry, &mut to)
            .map_err(|e| format!("writing {}: {e}", out.display()))?;
    }
    for need in [BOOTSTRAP, "libcef.dll", "libcef.lib", "icudtl.dat"] {
        if !dir.join(need).is_file() {
            return Err(format!("the CEF bundle holds no {need}"));
        }
    }
    Ok(())
}

fn download(url: &str, to: &Path, most: u64) -> Result<(), String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(STALL)
        .build()
        .map_err(|e| format!("the download client: {e}"))?;
    let answer = client
        .get(url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|e| format!("downloading the CEF bundle: {e}"))?;
    let mut file =
        std::fs::File::create(to).map_err(|e| format!("making {}: {e}", to.display()))?;
    let written = std::io::copy(&mut answer.take(most + 1), &mut file)
        .map_err(|e| format!("downloading the CEF bundle: {e}"))?;
    if written > most {
        return Err(format!("the CEF bundle is over {most} bytes"));
    }
    Ok(())
}

/// The installed bundle, or download, check and unpack it. Blocks for the
/// whole download (352 MB): never on a thread that serves something.
pub fn ensure(tools_dir: &Path) -> Result<PathBuf, NoBundle> {
    if let Some(dir) = installed(tools_dir) {
        return Ok(dir);
    }
    let dir = install_dir(tools_dir);
    let parent = tools_dir.join("cef");
    std::fs::create_dir_all(&parent).map_err(|e| format!("making {}: {e}", parent.display()))?;
    let zip = parent.join("download.zip");
    let result = download(CEF_URL, &zip, MAX_ZIP_BYTES)
        .map_err(NoBundle::Failed)
        .and_then(|()| unpack(&zip, CEF_SHA256, &dir));
    if zip.exists() {
        std::fs::remove_file(&zip).map_err(|e| format!("removing {}: {e}", zip.display()))?;
    }
    result.map(|()| dir)
}

/// Put the host next to CEF's files: OBS's own `bootstrap.exe` under the
/// host's name, and our DLL. A file that is there already stays: a process of
/// the host before may still hold it. Returns the program to start.
pub fn assemble(cef_dir: &Path, dll: &Path) -> Result<PathBuf, String> {
    let exe = cef_dir.join(HOST_EXE);
    for (from, to) in [
        (cef_dir.join(BOOTSTRAP), exe.clone()),
        (dll.to_path_buf(), cef_dir.join(HOST_DLL)),
    ] {
        if to.is_file() && sha256_of(&to)? == sha256_of(&from)? {
            continue;
        }
        std::fs::copy(&from, &to)
            .map_err(|e| format!("copying {} to {}: {e}", from.display(), to.display()))?;
    }
    Ok(exe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_with(names: &[&str], path: &Path) -> String {
        let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for n in names {
            w.start_file(*n, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(n.as_bytes()).unwrap();
        }
        w.finish().unwrap();
        sha256_of(path).unwrap()
    }

    #[test]
    fn a_host_that_is_there_is_not_written_again() {
        // Its last process may still hold the file.
        let dir = tempfile::tempdir().unwrap();
        let (cef, dll) = (dir.path().join("cef"), dir.path().join("x.dll"));
        std::fs::create_dir(&cef).unwrap();
        std::fs::write(cef.join(BOOTSTRAP), "program").unwrap();
        std::fs::write(&dll, "one").unwrap();
        let exe = assemble(&cef, &dll).unwrap();
        let written = |name: &str| {
            std::fs::metadata(cef.join(name))
                .unwrap()
                .modified()
                .unwrap()
        };
        let before = (written(HOST_EXE), written(HOST_DLL));
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(assemble(&cef, &dll).unwrap(), exe);
        assert_eq!((written(HOST_EXE), written(HOST_DLL)), before);
        // A new build is.
        std::fs::write(&dll, "two").unwrap();
        assemble(&cef, &dll).unwrap();
        assert_eq!(std::fs::read(cef.join(HOST_DLL)).unwrap(), b"two");
        assert_eq!(std::fs::read(exe).unwrap(), b"program");
    }

    const WHOLE: [&str; 7] = [
        "Release/bootstrap.exe",
        "Release/libcef.dll",
        "Release/libcef.lib",
        "Resources/icudtl.dat",
        "Resources/locales/sk.pak",
        "build/x/libcef_dll_wrapper.lib",
        "LICENSE.txt",
    ];

    #[test]
    fn libraries_and_resources_share_one_folder() {
        let t = |n: &str| target_of(n);
        assert_eq!(t("Release/libcef.dll"), Some("libcef.dll".into()));
        assert_eq!(t("Resources/locales/sk.pak"), Some("locales/sk.pak".into()));
        assert_eq!(t("LICENSE.txt"), Some("CEF-LICENSE.txt".into()));
        for not in ["build/a.lib", "include/a.h", "Release", "Debug/libcef.dll"] {
            assert_eq!(t(not), None, "{not}");
        }
        for evil in ["Release/../../x.dll", "../Release/x", "/Release/x"] {
            assert_eq!(t(evil), None, "{evil}");
        }
    }

    #[test]
    fn a_whole_bundle_is_unpacked_and_marked() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("a.zip");
        let sha = zip_with(&WHOLE, &zip);
        let to = dir.path().join("cef");
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join("old"), "x").unwrap();
        unpack(&zip, &sha, &to).unwrap();
        assert!(to.join("locales/sk.pak").is_file());
        assert!(to.join(COMPLETE).is_file());
        assert!(!to.join("old").exists());
        assert!(!to.join("x").exists());
    }

    #[test]
    fn a_wrong_checksum_unpacks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("a.zip");
        zip_with(&WHOLE, &zip);
        let to = dir.path().join("cef");
        let err = unpack(&zip, CEF_SHA256, &to).unwrap_err();
        assert!(matches!(err, NoBundle::WrongSum(_)), "{err}");
        assert!(err.to_string().contains("not the pinned"), "{err}");
        assert!(!to.exists());
    }

    #[test]
    fn a_bundle_without_the_browser_is_not_marked() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("a.zip");
        let sha = zip_with(&WHOLE[..1], &zip);
        let to = dir.path().join("cef");
        let err = unpack(&zip, &sha, &to).unwrap_err();
        assert!(matches!(&err, NoBundle::Failed(why) if why.contains("libcef.dll")));
        assert!(!to.join(COMPLETE).exists());
    }

    #[test]
    fn the_host_gets_the_bootstrap_under_its_own_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(BOOTSTRAP), "boot").unwrap();
        let dll = dir.path().join("sp_web_host.dll");
        std::fs::write(&dll, "ours").unwrap();
        let exe = assemble(dir.path(), &dll).unwrap();
        assert_eq!(std::fs::read(exe).unwrap(), b"boot");
        assert_eq!(std::fs::read(dir.path().join(HOST_DLL)).unwrap(), b"ours");
    }

    #[test]
    fn only_a_marked_folder_counts_as_installed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(installed(dir.path()), None);
        let to = install_dir(dir.path());
        std::fs::create_dir_all(&to).unwrap();
        assert_eq!(installed(dir.path()), None);
        std::fs::write(to.join(COMPLETE), "").unwrap();
        assert_eq!(installed(dir.path()), Some(to.clone()));
        // Nothing is downloaded then.
        assert_eq!(ensure(dir.path()), Ok(to));
    }

    #[test]
    fn a_bundle_lies_under_the_start_of_its_checksum() {
        let want = Path::new("tools").join("cef").join("3f120367db3f2314");
        assert_eq!(install_dir(Path::new("tools")), want);
    }

    /// The address of a server that gives one caller this answer.
    fn answers(status: &'static str) -> String {
        use std::io::Write;
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/cef.zip", server.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut caller, _) = server.accept().unwrap();
            let mut asked = [0u8; 4096];
            let _ = caller.read(&mut asked).unwrap();
            let head = "content-length: 10\r\nconnection: close";
            write!(caller, "HTTP/1.1 {status}\r\n{head}\r\n\r\n0123456789").unwrap();
        });
        url
    }

    #[test]
    fn a_download_is_whole_and_never_over_its_limit() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a.zip");
        download(&answers("200 OK"), &to, 10).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"0123456789");
        let err = download(&answers("200 OK"), &to, 9).unwrap_err();
        assert_eq!(err, "the CEF bundle is over 9 bytes");
        let none = dir.path().join("none.zip");
        assert!(download(&answers("404 Not Found"), &none, 10).is_err());
        assert!(!none.exists());
    }
}
