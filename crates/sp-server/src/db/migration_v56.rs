//! V56 (#415): an NDI input as an item of a presentation, as V55 did for a
//! web page: its settings are in `ndi_inputs`, and an item whose
//! `ndi_input_id` is set IS an NDI input, whatever its `item_kind` reads.

pub(super) const MIGRATION_V56: &str = "
CREATE TABLE ndi_inputs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source TEXT NOT NULL,
    crop_left INTEGER NOT NULL,
    crop_top INTEGER NOT NULL,
    crop_right INTEGER NOT NULL,
    crop_bottom INTEGER NOT NULL,
    gain_db REAL NOT NULL
);
ALTER TABLE presentation_items ADD COLUMN ndi_input_id INTEGER REFERENCES ndi_inputs(id)
";

#[cfg(test)]
#[path = "mod_tests_v56.rs"]
mod tests;
