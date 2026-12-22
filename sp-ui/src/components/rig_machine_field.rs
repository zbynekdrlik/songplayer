//! #405: Nastavenia "Pripojenia" — this PC's name on the rig, by which
//! dcontroller's Map joins the services of one machine
//! (`docs/rig-service.md`). Saved with the form on change, sent only when it
//! differs from the value the page loaded; a name the server would refuse is
//! refused here in Slovak and blocks the form's save. The texts are
//! `sp_core::rig`'s.

use std::collections::HashMap;

use leptos::prelude::*;
use sp_core::rig::{LABEL_SK, SETTING_RIG_MACHINE_NAME, TITLE_SK, TOOLTIP_SK, refusal, to_send};

use crate::store::DashboardStore;

/// The field's state: the stored value (its own key only, a `Memo`) and what
/// is typed.
#[derive(Clone, Copy)]
pub(crate) struct RigMachineChoice {
    stored: Memo<Option<String>>,
    typed: RwSignal<String>,
}

impl RigMachineChoice {
    /// Read from `store.settings`; the field follows the stored value
    /// whenever it changes (a load, a save).
    pub(crate) fn new(store: DashboardStore) -> Self {
        let stored = Memo::new(move |_| {
            store
                .settings
                .with(|s| s.get(SETTING_RIG_MACHINE_NAME).cloned())
        });
        let typed = RwSignal::new(String::new());
        Effect::new(move |_| typed.set(stored.get().unwrap_or_default()));
        Self { stored, typed }
    }

    /// Why the typed name cannot be saved (`None`: it can).
    pub(crate) fn refusal(self) -> Option<&'static str> {
        refusal(&self.typed.get_untracked())
    }

    /// Put the typed name into the save's body, only when it changed.
    pub(crate) fn add(self, body: &mut HashMap<String, String>) {
        let loaded = self.stored.get_untracked();
        if let Some(value) = to_send(loaded.as_deref(), &self.typed.get_untracked()) {
            body.insert(SETTING_RIG_MACHINE_NAME.to_string(), value);
        }
    }
}

#[component]
pub(crate) fn RigMachineField(state: RigMachineChoice) -> impl IntoView {
    view! {
        <fieldset data-testid="settings-rig-machine">
            <legend>{TITLE_SK}</legend>
            <label title=TOOLTIP_SK>
                {LABEL_SK}
                <input
                    type="text"
                    autocomplete="off"
                    data-testid="settings-rig-machine-name"
                    prop:value=move || state.typed.get()
                    on:input=move |ev| state.typed.set(event_target_value(&ev))
                />
            </label>
            <p class="settings-error" data-testid="settings-rig-machine-error">
                {move || refusal(&state.typed.get()).unwrap_or("")}
            </p>
            <p class="settings-hint">{TOOLTIP_SK}</p>
        </fieldset>
    }
}
