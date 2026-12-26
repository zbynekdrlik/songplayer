//! #430: the file dialog of the app's window.
//!
//! The page's own `<input type="file">` opens nothing there (WebView2 159 in
//! an app that runs as administrator, WebView2Feedback#5848), so its button
//! calls these two commands (`sp-ui/src/components/app_window.rs`). Only
//! they are open to the page, only in this window
//! (`capabilities/dashboard.json`).

use sp_server::presentation::picked::{PickedFile, PickedFiles};
use tauri::{State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

/// What a presentation takes; "Všetky súbory" is there for the rest.
const MEDIA: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "heic", "gif", "bmp", "tif", "tiff", "mp4", "mov", "m4v", "mkv",
    "webm", "avi", "mpg", "mpeg", "mts", "wmv", "mp3", "wav", "m4a", "aac", "flac", "ogg",
];

/// Open the dialog; the files picked in it, none when it was closed.
#[tauri::command]
pub async fn pick_files(
    window: WebviewWindow,
    files: State<'_, PickedFiles>,
) -> Result<Vec<PickedFile>, String> {
    tracing::info!("the page asks for files: the dialog opens");
    let (tell, told) = tokio::sync::oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Pridať súbory")
        .add_filter("Obrázky, videá, zvuk", MEDIA)
        .add_filter("Všetky súbory", &["*"])
        .pick_files(move |picked| {
            let _ = tell.send(picked);
        });
    let picked = told.await.map_err(|e| e.to_string())?.unwrap_or_default();
    let paths = picked.into_iter().filter_map(|p| p.into_path().ok());
    let picked = files.add(paths.collect());
    tracing::info!(count = picked.len(), "files picked in the dialog");
    Ok(picked)
}

/// A part of a picked file, as raw bytes.
#[tauri::command(async)]
pub fn picked_part(
    files: State<'_, PickedFiles>,
    key: usize,
    start: u64,
    len: u64,
) -> Result<tauri::ipc::Response, String> {
    let part = files.part(key, start, len);
    part.map(tauri::ipc::Response::new).map_err(|e| {
        tracing::warn!(key, start, "a picked file cannot be read: {e}");
        e.to_string()
    })
}
