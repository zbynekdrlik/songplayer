//! V57 (#415): the settings of the one NDI input that was a program source of
//! its own (`ndi_input_enabled`, `ndi_input_source`). A computer over NDI is
//! an item of a presentation (V56); nothing reads them.

pub(super) const MIGRATION_V57: &str = "
DELETE FROM settings WHERE key IN ('ndi_input_enabled', 'ndi_input_source')
";

#[cfg(test)]
#[path = "mod_tests_v57.rs"]
mod tests;
