//! V61 (#449): an NDI input whose sound is what arrives on the Dante
//! device's receive channels (`playback::dante_in`).

pub(super) const MIGRATION_V61: &str =
    "ALTER TABLE ndi_inputs ADD COLUMN dante INTEGER NOT NULL DEFAULT 0";

#[cfg(test)]
#[path = "mod_tests_v61.rs"]
mod tests;
