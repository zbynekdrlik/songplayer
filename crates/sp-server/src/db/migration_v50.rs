//! V50 (#389 review): a push's receipt keeps the pushing node's global
//! presentation gain (`playlist_fx_wire`), which the presentations that
//! take PP's copy play with (`playlist_fx_profile`). A receipt stored
//! before it reads 0 dB.

pub(super) const MIGRATION_V50: &str = "
ALTER TABLE playlist_fx_receipts ADD COLUMN presentation_gain_db REAL NOT NULL DEFAULT 0
";

#[cfg(test)]
#[path = "mod_tests_v50.rs"]
mod tests;
