//! #362: the presentations page's view rules (WASM-safe, tested here; the
//! sp-ui crate has no test job).

/// A tile's thumbnail URL. The item id alone is no cache key: SQLite gives a
/// removed newest item's id to the next one (`presentation_items` has no
/// AUTOINCREMENT), and the picture is cached a day — so the URL carries the
/// video id, which never repeats.
pub fn thumb_url(presentation: i64, item: i64, video_id: i64) -> String {
    format!("/api/v1/presentations/{presentation}/items/{item}/thumb?v={video_id}")
}

#[cfg(test)]
#[path = "presentation_view_tests.rs"]
mod tests;
