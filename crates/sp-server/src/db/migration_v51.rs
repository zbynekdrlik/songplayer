//! V51 (#392 gap 2): a presentation item's own transition INTO it
//! (`presentation_items.xfade_ms`): NULL = the presentation's (the slideshow
//! fade, as before), 0 = a cut, N ms = a crossfade.

pub(super) const MIGRATION_V51: &str = "
ALTER TABLE presentation_items ADD COLUMN xfade_ms INTEGER
";

#[cfg(test)]
#[path = "mod_tests_v51.rs"]
mod tests;
