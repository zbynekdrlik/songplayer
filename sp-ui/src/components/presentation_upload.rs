//! #362: one file sent to a presentation in 8 MiB parts (Cloudflare caps a
//! body at 100 MB); the app queues the files (#377, `components/uploads.rs`).

use serde::{Deserialize, Serialize};

use wasm_bindgen::JsValue;

use crate::api;
use crate::components::app_window::Picked;

/// A file to send: the browser's, or one picked in the app's own dialog
/// (#430).
pub enum Source {
    Browser(web_sys::File),
    App(Picked),
}

impl Source {
    pub fn name(&self) -> String {
        match self {
            Self::Browser(file) => file.name(),
            Self::App(file) => file.name.clone(),
        }
    }

    fn size(&self) -> f64 {
        match self {
            Self::Browser(file) => file.size(),
            Self::App(file) => file.size,
        }
    }

    /// The bytes from `start` to `end`, as a request body.
    async fn part(&self, start: f64, end: f64) -> Result<JsValue, String> {
        match self {
            Self::Browser(file) => file
                .slice_with_f64_and_f64(start, end)
                .map(JsValue::from)
                .map_err(|_| "súbor sa nedá prečítať".to_string()),
            Self::App(file) => file.part(start, end - start).await,
        }
    }
}

#[derive(Deserialize)]
struct Started {
    upload_id: String,
    chunk_size: f64,
}

/// Send `file` to presentation `id` in parts; `progress` gets 0..=100.
pub async fn send_file(id: i64, file: Source, progress: impl Fn(u32)) -> Result<(), String> {
    #[derive(Serialize)]
    struct Start {
        name: String,
        // The server reads a u64: an f64 is sent as `68.0` and refused (400).
        size: u64,
    }
    let size = file.size();
    let started: Started = api::post_json(
        &format!("/api/v1/presentations/{id}/uploads"),
        &Start {
            name: file.name(),
            size: size as u64,
        },
    )
    .await?;
    let chunk = started.chunk_size;
    let parts = (size / chunk).ceil().max(1.0) as u64;
    for n in 0..parts {
        let start = n as f64 * chunk;
        let end = (start + chunk).min(size);
        let part = file.part(start, end).await?;
        let url = format!(
            "/api/v1/presentations/{id}/uploads/{}/{n}",
            started.upload_id
        );
        let resp = gloo_net::http::Request::put(&url)
            .body(part)
            .map_err(|e| e.to_string())?
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.ok() {
            return Err(format!("časť {} → {}", n + 1, resp.status()));
        }
        progress(((n + 1) * 100 / parts) as u32);
    }
    #[derive(Serialize)]
    struct Done {}
    let url = format!(
        "/api/v1/presentations/{id}/uploads/{}/done",
        started.upload_id
    );
    let resp = gloo_net::http::Request::post(&url)
        .json(&Done {})
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status() != 202 {
        return Err(resp
            .text()
            .await
            .unwrap_or_else(|_| resp.status().to_string()));
    }
    Ok(())
}
