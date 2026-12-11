//! V49 (#378): a presentation's slideshow (`sp_core::presentation_slideshow`):
//! on / off, how long a photo stands, how long one item crossfades into the
//! next, and whether the set starts again after its last item. Every
//! playlist row gets the default (off, 5 s, 1 s, no loop); only a
//! presentation reads them.

pub(super) const MIGRATION_V49: &str = "
ALTER TABLE playlists ADD COLUMN slideshow INTEGER NOT NULL DEFAULT 0;
ALTER TABLE playlists ADD COLUMN slide_ms INTEGER NOT NULL DEFAULT 5000;
ALTER TABLE playlists ADD COLUMN slide_fade_ms INTEGER NOT NULL DEFAULT 1000;
ALTER TABLE playlists ADD COLUMN slide_loop INTEGER NOT NULL DEFAULT 0
";

#[cfg(test)]
#[path = "mod_tests_v49.rs"]
mod tests;
