//! V53 (#392 gap 3): how a presentation item's pictures are placed on every
//! output: `fit` (the whole picture, the default: a photo as before), `fill`
//! (the target covered, the overflow cut off) or `stretch`
//! (`presentation_items.fit`; the API refuses any other text).

pub(super) const MIGRATION_V53: &str = "
ALTER TABLE presentation_items ADD COLUMN fit TEXT NOT NULL DEFAULT 'fit'
";

#[cfg(test)]
#[path = "mod_tests_v53.rs"]
mod tests;
