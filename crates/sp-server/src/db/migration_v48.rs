//! V48 (#376): where a presentation item starts and ends, in ms of its file;
//! NULL = the file's own start / end. They belong to the item, not its video
//! (one file twice in a presentation plays two parts). `fade_ms` = how long it
//! fades in at its start and out at its end, 1 s unless set.

pub(super) const MIGRATION_V48: &str = "
ALTER TABLE presentation_items ADD COLUMN start_ms INTEGER;
ALTER TABLE presentation_items ADD COLUMN end_ms INTEGER;
ALTER TABLE presentation_items ADD COLUMN fade_ms INTEGER NOT NULL DEFAULT 1000
";

#[cfg(test)]
#[path = "mod_tests_v48.rs"]
mod tests;
