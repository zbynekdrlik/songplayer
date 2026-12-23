//! V55 (#415): a web page as an item of a presentation.
//!
//! `presentation_items.video_id` may not be empty and the CHECK on
//! `item_kind` has no `web`; changing either would rebuild a table with the
//! operators' data. So a page's settings are in `web_pages`, and an item
//! whose `web_page_id` is set IS a page, whatever its `item_kind` reads
//! (`presentation::store`). A page's id is never used again: the page host
//! keeps a loaded page by it.

pub(super) const MIGRATION_V55: &str = "
CREATE TABLE web_pages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    url TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    zoom_percent INTEGER NOT NULL,
    gain_db REAL NOT NULL,
    keep_loaded INTEGER NOT NULL
);
ALTER TABLE presentation_items ADD COLUMN web_page_id INTEGER REFERENCES web_pages(id)
";

#[cfg(test)]
#[path = "mod_tests_v55.rs"]
mod tests;
