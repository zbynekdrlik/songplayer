fn main() {
    // Set build metadata for runtime version display
    println!(
        "cargo:rustc-env=BUILD_VERSION={}",
        std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "unknown".into())
    );
    println!("cargo:rustc-env=BUILD_TIMESTAMP={}", chrono_lite_now());

    // #430: the page is a remote origin to Tauri, so its commands are named
    // here and allowed to it in `capabilities/dashboard.json`.
    let commands = tauri_build::AppManifest::new().commands(&["pick_files", "picked_part"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands))
        .expect("the Tauri build failed");
}

fn chrono_lite_now() -> String {
    // Simple UTC timestamp without pulling in chrono for build script
    let duration = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}", duration.as_secs())
}
