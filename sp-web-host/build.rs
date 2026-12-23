//! Links `lib/libcef.lib`, the import library of OBS's CEF build (names only,
//! no code of CEF), kept here so that no build downloads CEF. `web-host.yml`
//! compares it with the pinned bundle.

use std::path::PathBuf;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("lib");
    println!(
        "cargo::rerun-if-changed={}",
        dir.join("libcef.lib").display()
    );
    println!("cargo::rustc-link-search=native={}", dir.display());
    println!("cargo::rustc-link-lib=dylib=libcef");
}
