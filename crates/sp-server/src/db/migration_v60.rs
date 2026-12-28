//! V60 (#279 P5): the settings of the superseded CPU video path
//! (`program_ndi_source`, `video_decode`, `video_hw_decode`). Songs decode on
//! the graphics card and NDI `SP-program` comes back from it; nothing reads
//! them.

pub(super) const MIGRATION_V60: &str = "
SELECT 1
";

#[cfg(test)]
#[path = "mod_tests_v60.rs"]
mod tests;
