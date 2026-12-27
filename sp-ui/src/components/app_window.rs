//! #430: the dashboard inside the app's own window (Tauri's WebView2), where
//! `<input type="file">` opens nothing. The app opens the dialog and gives
//! the picked files by key (`src-tauri/src/picker.rs`).

use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI_INTERNALS__"], js_name = invoke, catch)]
    async fn invoke(command: &str, args: JsValue) -> Result<JsValue, JsValue>;
}

/// The page runs in the app's window: Tauri puts this object there.
pub fn here() -> bool {
    web_sys::window().is_some_and(|w| {
        web_sys::js_sys::Reflect::has(&w, &"__TAURI_INTERNALS__".into()).unwrap_or(false)
    })
}

/// A file picked in the app's dialog.
#[derive(Deserialize)]
pub struct Picked {
    key: u32,
    pub name: String,
    pub size: f64,
}

/// Let the operator pick; none when the dialog was closed.
pub async fn pick_files() -> Result<Vec<Picked>, String> {
    let picked = call("pick_files", &serde_json::json!({})).await?;
    let text = web_sys::js_sys::JSON::stringify(&picked).map_err(said)?;
    serde_json::from_str(&String::from(text)).map_err(|e| e.to_string())
}

impl Picked {
    /// `len` bytes from `start`, as an `ArrayBuffer`.
    pub async fn part(&self, start: f64, len: f64) -> Result<JsValue, String> {
        // The app reads whole numbers: an f64 is sent as `68.0` and refused.
        #[derive(Serialize)]
        struct Part {
            key: u32,
            start: u64,
            len: u64,
        }
        let part = Part {
            key: self.key,
            start: start as u64,
            len: len as u64,
        };
        call("picked_part", &part).await
    }
}

async fn call(command: &str, args: &impl Serialize) -> Result<JsValue, String> {
    let args = serde_json::to_string(args).map_err(|e| e.to_string())?;
    let args = web_sys::js_sys::JSON::parse(&args).map_err(said)?;
    invoke(command, args).await.map_err(said)
}

/// The app's refusal is a text; an exception says itself.
fn said(e: JsValue) -> String {
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}
