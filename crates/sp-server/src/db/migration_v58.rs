//! V58 (#415): a web page's own CSS (`sp_core::web_page::WebPage::css`),
//! empty = none.

pub(super) const MIGRATION_V58: &str =
    "ALTER TABLE web_pages ADD COLUMN css TEXT NOT NULL DEFAULT ''";

#[cfg(test)]
#[path = "mod_tests_v58.rs"]
mod tests;
