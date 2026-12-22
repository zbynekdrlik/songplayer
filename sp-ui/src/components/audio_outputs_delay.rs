//! #289 step 4: an output row's "Oneskorenie (ms)" — from a block's stamp to
//! its sound leaving the device, a number with fractions. A child of
//! `audio_outputs.rs`, saved with the list. A value that is no number is
//! noted and refused at save. Under the field a note, when there is one: the
//! number still counts the old way (a card not opened since the move), or it
//! is shorter than the output can play, which plays at its least one.

use leptos::prelude::*;
use sp_core::audio_delay::{
    HAND_OFF_SK, TOOLTIP_SK, parse_typed, plays_later_sk, set_typed, shown,
};
use sp_core::audio_outputs::OutputEntry;

use super::{ProgramOutputs, Unreadable, edit, mark, read};

#[component]
pub(super) fn DelayField(
    id: StoredValue<String>,
    entries: RwSignal<Vec<OutputEntry>>,
    live: RwSignal<ProgramOutputs>,
    bad: Unreadable,
) -> impl IntoView {
    let note = Memo::new(move |_| {
        let row = id.get_value();
        let (delay_ms, old) = read(entries, &row, |e| (e.delay_ms, e.hand_off_delay));
        if old {
            return Some(HAND_OFF_SK.to_string());
        }
        let least = live.with(|l| {
            let o = l.outputs.iter().find(|o| o.id == row);
            o.and_then(|o| o.min_delay_ms)
        });
        plays_later_sk(delay_ms, least, false)
    });
    view! {
        <label title=TOOLTIP_SK>
            "Oneskorenie (ms)"
            <input
                type="number"
                step="any"
                min="0"
                max="2500"
                autocomplete="off"
                data-testid="audio-output-delay"
                prop:value=move || read(entries, &id.get_value(), |e| shown(e.delay_ms))
                on:input=move |ev| {
                    let row = id.get_value();
                    let parsed = parse_typed(&event_target_value(&ev));
                    mark(bad, &row, "delay_ms", 0, parsed.is_none());
                    // Only a new value (or the first typed one of an old
                    // entry) is written: "84." must not snap back to "84".
                    if let Some(v) = parsed
                        && read(entries, &row, |e| (e.delay_ms, e.hand_off_delay)) != (v, false)
                    {
                        edit(entries, &row, |e| set_typed(e, v));
                    }
                }
            />
        </label>
        <span class="audio-output-note" data-testid="audio-output-delay-note">
            {note}
        </span>
    }
}
