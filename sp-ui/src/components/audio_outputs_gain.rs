//! #403: an output row's own gain, "Zisk (dB)" — the level for the system
//! connected to that output, −60 … +12 dB after the program's limiter. A
//! child of `audio_outputs.rs` (its rows' `read` / `edit` / `mark`); saved
//! with the list by "Uložiť výstupy", like every other field of the row. A
//! value that is no number is noted and refused at save, never stored as 0;
//! one out of range is refused by the list's own validation
//! (`pole „zisk“ musí byť číslo od −60 do +12 dB`).

use leptos::prelude::*;
use sp_core::audio_outputs::OutputEntry;
use sp_core::output_gain::{OUTPUT_LABEL_SK, OUTPUT_TOOLTIP_SK, parse_typed};

use super::{Unreadable, edit, mark, read};

#[component]
pub(super) fn GainField(
    id: StoredValue<String>,
    entries: RwSignal<Vec<OutputEntry>>,
    bad: Unreadable,
) -> impl IntoView {
    view! {
        <label title=OUTPUT_TOOLTIP_SK>
            {OUTPUT_LABEL_SK}
            <input
                type="number"
                step="0.5"
                min="-60"
                max="12"
                autocomplete="off"
                data-testid="audio-output-gain"
                prop:value=move || read(entries, &id.get_value(), |e| e.gain_db.to_string())
                on:input=move |ev| {
                    let row = id.get_value();
                    let parsed = parse_typed(&event_target_value(&ev));
                    mark(bad, &row, "gain_db", 0, parsed.is_none());
                    // Only a new value is written: "-2." must not snap the
                    // field back to "-2" while it is typed.
                    if let Some(v) = parsed
                        && read(entries, &row, |e| e.gain_db) != v
                    {
                        edit(entries, &row, |e| e.gain_db = v);
                    }
                }
            />
        </label>
    }
}
