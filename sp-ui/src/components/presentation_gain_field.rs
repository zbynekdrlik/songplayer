//! #389: Nastavenia "Zvuk playlistov" — one volume (dB) for every
//! presentation, on top of each one's own. Saved with the form on change,
//! sent only when it differs from the value the page loaded
//! (`sp_core::presentation_gain::to_send`). A blank or unreadable value (a
//! number input reports "-" or "1e" as "") is refused in Slovak and the
//! form's save is blocked: it is never sent as 0 dB (#403 review).

use std::collections::HashMap;

use leptos::prelude::*;
use sp_core::presentation_gain::{
    LABEL_SK, SETTING_PRESENTATION_GAIN_DB, TOOLTIP_SK, refusal, shown, to_send,
};

use crate::store::DashboardStore;

/// The field's state: the stored value (its own key only, a `Memo`) and
/// what is typed.
#[derive(Clone, Copy)]
pub(crate) struct PresentationGainChoice {
    stored: Memo<Option<String>>,
    typed: RwSignal<String>,
}

impl PresentationGainChoice {
    /// Read from `store.settings`; the field follows the stored value
    /// whenever it changes (a load, a save).
    pub(crate) fn new(store: DashboardStore) -> Self {
        let stored = Memo::new(move |_| {
            store
                .settings
                .with(|s| s.get(SETTING_PRESENTATION_GAIN_DB).cloned())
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
            body.insert(SETTING_PRESENTATION_GAIN_DB.to_string(), value);
        }
    }
}

#[component]
pub(crate) fn PresentationGainField(state: PresentationGainChoice) -> impl IntoView {
    view! {
        <label title=TOOLTIP_SK data-testid="settings-presentation-gain">
            {LABEL_SK}
            <input
                type="number"
                step="0.5"
                min="-30"
                max="12"
                autocomplete="off"
                data-testid="settings-presentation-gain-input"
                prop:value=move || state.typed.get()
                on:input=move |ev| state.typed.set(event_target_value(&ev))
            />
        </label>
        <span class="settings-error" data-testid="settings-presentation-gain-error">
            {move || refusal(&state.typed.get()).unwrap_or("")}
        </span>
    }
}
