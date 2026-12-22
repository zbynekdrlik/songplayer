//! Links `libcef.lib` of the pinned CEF bundle (`sp-web-trial bundle`), whose
//! folder is named by `SP_CEF_DIR`. A `cargo check` does not link, so there a
//! missing folder is only a warning.

use std::path::PathBuf;

fn main() {
    println!("cargo::rerun-if-env-changed=SP_CEF_DIR");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Some(dir) = std::env::var_os("SP_CEF_DIR").map(PathBuf::from) else {
        println!("cargo::warning=SP_CEF_DIR is not set: this build can be checked, not linked");
        return;
    };
    let lib = dir.join("libcef.lib");
    if !lib.is_file() {
        println!(
            "cargo::error=SP_CEF_DIR holds no libcef.lib: {}",
            lib.display()
        );
        return;
    }
    println!("cargo::rerun-if-changed={}", lib.display());
    println!("cargo::rustc-link-search=native={}", dir.display());
    println!("cargo::rustc-link-lib=dylib=libcef");
}
