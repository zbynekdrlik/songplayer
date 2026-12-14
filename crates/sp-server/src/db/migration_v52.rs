//! V52 (#392 gap 5): a presentation video item's end: 0 = black (as
//! before), 1 = hold its last picture (`presentation_items.end_hold`).

pub(super) const MIGRATION_V52: &str = "
ALTER TABLE presentation_items ADD COLUMN end_hold INTEGER NOT NULL DEFAULT 0
";

#[cfg(test)]
#[path = "mod_tests_v52.rs"]
mod tests;
