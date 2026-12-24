//! V57 (#415): the VBAN stream an NDI input's sound comes from
//! (`sp_core::ndi_item::VbanSound`); no `vban_stream` = NDI's own sound.

pub(super) const MIGRATION_V57: &str = "
ALTER TABLE ndi_inputs ADD COLUMN vban_stream TEXT;
ALTER TABLE ndi_inputs ADD COLUMN vban_from TEXT;
ALTER TABLE ndi_inputs ADD COLUMN vban_port INTEGER
";

#[cfg(test)]
#[path = "mod_tests_v57.rs"]
mod tests;
