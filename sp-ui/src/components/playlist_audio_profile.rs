//! #355: Nastavenia "Zvuk playlistov" — which set of playlist sounds this
//! node plays: SNV's own, or PP's (a joint event with PP). One select,
//! saved with the form's "Uložiť", sent only when it differs from the
//! value the page loaded (`sp_core::audio_fx_profile::profile_to_send`).
//! Under it, read once from `GET /api/v1/status`: when PP's set last came
//! here, what did not match, the playlists PP did not send, and (on PP)
//! the last push this node sent.

use std::collections::HashMap;

use leptos::prelude::*;
use serde::Deserialize;
use sp_core::audio_fx_profile::{
    FxProfile, FxProfileStatus, LABEL_SK, SETTING_AUDIO_FX_PROFILE, TOOLTIP_SK, missing_sk,
    profile, profile_to_send, push_sk, received_sk,
};

use crate::store::DashboardStore;

/// The select's state: the stored value (its own key only, a `Memo`) and
/// the choice.
#[derive(Clone, Copy)]
pub(crate) struct FxProfileChoice {
    stored: Memo<Option<String>>,
    chosen: RwSignal<FxProfile>,
}

impl FxProfileChoice {
    /// Read from `store.settings`; the select follows the stored value
    /// whenever it changes (a load, a save).
    pub(crate) fn new(store: DashboardStore) -> Self {
        let stored = Memo::new(move |_| {
            store
                .settings
                .with(|s| s.get(SETTING_AUDIO_FX_PROFILE).cloned())
        });
        let chosen = RwSignal::new(FxProfile::Snv);
        Effect::new(move |_| {
            chosen.set(stored.with(|v| profile(v.as_deref())));
        });
        Self { stored, chosen }
    }

    /// Put the choice into the save's body, only when it changed.
    pub(crate) fn add(self, body: &mut HashMap<String, String>) {
        let loaded = self.stored.get_untracked();
        if let Some(value) = profile_to_send(loaded.as_deref(), self.chosen.get_untracked()) {
            body.insert(SETTING_AUDIO_FX_PROFILE.to_string(), value);
        }
    }
}

/// The one block of `/api/v1/status` this section reads.
#[derive(Debug, Clone, Default, Deserialize)]
struct StatusSlice {
    #[serde(default)]
    audio_fx_profile: FxProfileStatus,
}

#[component]
pub(crate) fn FxProfileSection(state: FxProfileChoice) -> impl IntoView {
    let status = RwSignal::new(None::<FxProfileStatus>);
    Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            if let Ok(slice) = crate::api::get::<StatusSlice>("/api/v1/status").await {
                // The page may be gone by now (a navigation).
                let _ = status.try_set(Some(slice.audio_fx_profile));
            }
        });
    });
    let options = FxProfile::ALL
        .into_iter()
        .map(|p| {
            view! {
                <option value=p.as_str() selected=move || state.chosen.get() == p>
                    {p.label_sk()}
                </option>
            }
        })
        .collect_view();
    let line = move |f: fn(&FxProfileStatus) -> String| {
        move || status.with(|s| s.as_ref().map(f).unwrap_or_default())
    };
    view! {
        <fieldset data-testid="settings-audio-fx-profile">
            <legend>{LABEL_SK}</legend>
            <label title=TOOLTIP_SK>
                {LABEL_SK}
                <select
                    data-testid="settings-audio-fx-profile-select"
                    prop:value=move || state.chosen.get().as_str()
                    on:change=move |ev| state.chosen.set(profile(Some(&event_target_value(&ev))))
                >
                    {options}
                </select>
            </label>
            <p class="ui-usage-line" data-testid="settings-audio-fx-profile-received">
                {line(received_sk)}
            </p>
            <p class="ui-usage-line" data-testid="settings-audio-fx-profile-missing">
                {line(missing_sk)}
            </p>
            <p class="ui-usage-line" data-testid="settings-audio-fx-profile-push">
                {line(push_sk)}
            </p>
        </fieldset>
    }
}
