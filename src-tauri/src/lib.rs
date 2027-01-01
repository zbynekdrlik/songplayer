//! SongPlayer Tauri desktop shell library.
//!
//! Embeds `sp-server` and runs it in the background while providing
//! a system-tray icon and a WebView window pointing at the dashboard.

use std::path::PathBuf;
use std::sync::Arc;

use tauri::Manager;

mod picker;
mod tray;
mod tray_icons;

/// Run the Tauri application.
pub fn run() {
    // `songplayer.<date>.log`, 30 days (#455). Every way this process ends by
    // itself flushes it. Without it the app runs all the same.
    let data_dir = data_directory();
    let filter = "info,sp_server=debug";
    let log = wstack_log::start("songplayer", env!("BUILD_VERSION"), Some(&data_dir), filter);
    let log = Arc::new(log.inspect_err(|e| eprintln!("{e}")).ok());

    // Install the panic hook as early as possible so a startup-phase panic is
    // captured to a durable crash file before release `panic = "abort"` aborts
    // the process (#156). Idempotent with sp_server::start()'s own call.
    // It hands on to the log's own, which waits for the disk.
    sp_server::install_panic_hook(data_dir.join("songplayer-panic.log"));

    tracing::info!("SongPlayer v{} starting", env!("BUILD_VERSION"));

    std::fs::create_dir_all(&data_dir).expect("Failed to create data directory");

    // #414: the keeper first, so it covers the rest of the start too. A start
    // by the keeper is watched by it already.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let restarted = sp_keeper::args::restarted(&args);
    // A run lives through its crashes: the keeper tells a restart its id.
    let run = sp_keeper::args::run(&args).unwrap_or_else(|| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        now.map_or(0, |since| since.as_millis() as i64)
    });
    if let Some(crashes) = restarted {
        tracing::warn!(crashes, "started again by the keeper after a crash");
    } else if let Err(e) = sp_keeper::start(&data_dir, run) {
        tracing::error!("the keeper did not start: {e} - after a crash nothing starts this app");
    }
    // #418: after the keeper, which outlives this process, and before
    // everything else this process starts.
    if let Err(e) = sp_keeper::hold_children() {
        tracing::error!("{e} - a download can outlive this app and hold its sound ports");
    }

    // Create Tokio runtime for sp-server.
    let runtime = tokio::runtime::Runtime::new().expect("Failed to create Tokio runtime");
    // Clone the runtime handle BEFORE moving `runtime` into the background
    // thread — the tray Exit handler needs it to block on the server's
    // JoinHandle during graceful shutdown (#81).
    let runtime_handle = runtime.handle().clone();

    // Create shutdown channel.
    let (shutdown_tx, _) = tokio::sync::broadcast::channel::<()>(1);
    let shutdown_tx_clone = shutdown_tx.clone();

    // Spawn sp-server in background and keep the JoinHandle so the tray
    // Exit handler can await its completion before exiting the process.
    let server_data_dir = data_dir.clone();
    let server_shutdown = shutdown_tx.subscribe();
    let server_log = log.clone();
    let server_join = runtime.spawn(async move {
        // Look for dist/ next to the executable (NSIS install puts it there).
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let dist_dir = exe_dir
            .map(|d| d.join("dist"))
            .filter(|d| d.join("index.html").exists());

        let config = sp_server::ServerConfig {
            db_path: server_data_dir.join("songplayer.db"),
            cache_dir: server_data_dir.join("cache"),
            port: sp_core::config::DEFAULT_API_PORT,
            dist_dir,
            restarted,
            run,
        };
        if let Err(e) = sp_server::start(config, server_shutdown).await {
            // #229: a server that failed must not leave the shell up without
            // it — the tray and the single-instance lock would hide the
            // failure and turn a relaunch into a focus of this window.
            tracing::error!("Server error: {e} — SongPlayer exits so a relaunch starts afresh");
            flush(&server_log);
            std::process::exit(1);
        }
    });
    let server_join = std::sync::Arc::new(std::sync::Mutex::new(Some(server_join)));

    // Keep runtime alive in background thread.
    let _runtime_guard = std::thread::spawn(move || {
        runtime.block_on(async {
            tokio::signal::ctrl_c().await.ok();
        });
    });

    // Build Tauri app.
    let server_join_for_tray = server_join.clone();
    let runtime_handle_for_tray = runtime_handle.clone();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // Focus existing window on second launch attempt.
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(sp_server::presentation::picked::PickedFiles::default())
        .invoke_handler(tauri::generate_handler![
            picker::pick_files,
            picker::picked_part
        ])
        .setup(move |app| {
            // Setup tray icon.
            tray::setup_tray(
                app.handle(),
                shutdown_tx_clone,
                runtime_handle_for_tray.clone(),
                server_join_for_tray.clone(),
            )?;

            // Hide window on close (minimize to tray).
            let window = app.get_webview_window("main").unwrap();
            let window_clone = window.clone();
            window.on_window_event(move |event| {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window_clone.hide();
                }
            });

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(move |_, event| {
            if let tauri::RunEvent::Exit = event {
                flush(&log);
            }
        });
}

/// What was said is on the disk before the process ends.
fn flush(log: &Option<wstack_log::Log>) {
    if let Some(log) = log {
        log.flush();
    }
}

fn data_directory() -> PathBuf {
    // Windows: C:\ProgramData\SongPlayer
    // Linux: ~/.local/share/songplayer
    #[cfg(windows)]
    {
        PathBuf::from(r"C:\ProgramData\SongPlayer")
    }
    #[cfg(not(windows))]
    {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("songplayer")
    }
}
