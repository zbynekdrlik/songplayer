//! #403: Nastavenia "Zvukové výstupy" — the gain (dB) of NDI `SP-program`'s
//! audio, the level for the systems that take the program over NDI. Saved
//! with the form on change, sent only when it differs from the value the
//! page loaded (`sp_core::output_gain::to_send`). A blank or unreadable value
//! (a number input reports "-" or "1e" as "") is refused in Slovak and the
//! form's save is blocked: it is never sent as 0 dB (#403 review).

use std::collections::HashMap;

use leptos::prelude::*;
use sp_core::output_gain::{
    NDI_LABEL_SK, NDI_TOOLTIP_SK, SETTING_PROGRAM_NDI_GAIN_DB, refusal, shown, to_send,
};

use crate::store::DashboardStore;

/// The field's state: the stored value (its own key only, a `Memo`) and
/// what is typed.
#[derive(Clone, Copy)]
pub(crate) struct NdiGainChoice {
    stored: Memo<Option<String>>,
    typed: RwSignal<String>,
}

impl NdiGainChoice {
    /// Read from `store.settings`; the field follows the stored value
    /// whenever it changes (a load, a save).
    pub(crate) fn new(store: DashboardStore) -> Self {
        let stored = Memo::new(move |_| {
            store
                .settings
                .with(|s| s.get(SETTING_PROGRAM_NDI_GAIN_DB).cloned())
        });
        let typed = RwSignal::new(String::new());
        Effect::new(move |_| {
            typed.set(stored.with(|v| shown(v.as_deref())));
        });
        Self { stored, typed }
    }

    /// Why the typed gain cannot be saved (`None`: it can).
    pub(crate) fn refusal(self) -> Option<&'static str> {
        refusal(&self.typed.get_untracked())
    }

    /// Put the typed gain into the save's body, only when it changed.
    pub(crate) fn add(self, body: &mut HashMap<String, String>) {
        let loaded = self.stored.get_untracked();
        if let Some(value) = to_send(loaded.as_deref(), &self.typed.get_untracked()) {
            body.insert(SETTING_PROGRAM_NDI_GAIN_DB.to_string(), value);
        }
    }
}

#[component]
pub(crate) fn NdiGainField(state: NdiGainChoice) -> impl IntoView {
    view! {
        <fieldset data-testid="settings-program-ndi-gain">
            <legend>"Zvuk NDI SP-program"</legend>
            <label title=NDI_TOOLTIP_SK>
                {NDI_LABEL_SK}
                <input
                    type="number"
                    step="0.5"
                    min="-60"
                    max="12"
                    autocomplete="off"
                    data-testid="settings-program-ndi-gain-input"
                    prop:value=move || state.typed.get()
                    on:input=move |ev| state.typed.set(event_target_value(&ev))
                />
            </label>
            <span class="settings-error" data-testid="settings-program-ndi-gain-error">
                {move || refusal(&state.typed.get()).unwrap_or("")}
            </span>
            <span class="settings-hint">{NDI_TOOLTIP_SK}</span>
        </fieldset>
    }
}
