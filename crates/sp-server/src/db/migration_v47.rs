//! V47 (#362): a presentation's items.
//!
//! A presentation is a playlist of kind `presentation`; each item is one of
//! its `videos` rows (the imported file or the downloaded YouTube video) with
//! its place in the order, what kind of item it is, the title shown and the
//! name it came in under. An item goes with its playlist and with its video.

pub(super) const MIGRATION_V47: &str = "
CREATE TABLE IF NOT EXISTS presentation_items (
    id INTEGER PRIMARY KEY,
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    video_id INTEGER NOT NULL REFERENCES videos(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    item_kind TEXT NOT NULL CHECK (item_kind IN ('image', 'video', 'audio', 'youtube')),
    title TEXT NOT NULL,
    source_name TEXT NOT NULL DEFAULT '',
    added_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS presentation_items_order ON presentation_items (playlist_id, position)
";

#[cfg(test)]
#[path = "mod_tests_v47.rs"]
mod tests;
