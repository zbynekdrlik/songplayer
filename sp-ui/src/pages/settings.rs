//! Settings page. #248 (mockup v2): categories in a left column, one shown
//! at a time (`SettingsCat`, `/settings#<key>` opens one); the main form saves
//! every committed change, the audio outputs and the Resolume hosts keep their
//! own explicit save (a half-typed output saved live would rebuild a running
//! audio output).

use leptos::prelude::*;
use std::collections::HashMap;

use crate::api;
use crate::components::settings_cat::{SettingsCat, SettingsCatChoice};
use crate::components::{
    audio_outputs, data_size_line, resolume_hosts, settings_form, ui_usage_line, web_logout,
};
use crate::store::DashboardStore;

#[component]
pub fn SettingsPage() -> impl IntoView {
    let store = use_context::<DashboardStore>().expect("DashboardStore in context");

    // Load settings on mount. #233: both sections save nothing until this
    // load landed (`loaded`): what they show before it is no stored value.
    let loaded = RwSignal::new(None::<bool>);
    let _load = Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            match api::get::<HashMap<String, String>>("/api/v1/settings").await {
                Ok(settings) => {
                    store.settings.set(settings);
                    loaded.set(Some(true));
                }
                Err(_) => loaded.set(Some(false)),
            }
        });
    });

    let hash = web_sys::window()
        .and_then(|w| w.location().hash().ok())
        .unwrap_or_default();
    let chosen = RwSignal::new(sp_core::shell::settings_category(&hash));
    provide_context(SettingsCatChoice(chosen));
    // A link to another `#<key>` on this page (no reload) opens it too.
    let on_hash = window_event_listener(leptos::ev::hashchange, move |_| {
        let hash = web_sys::window()
            .and_then(|w| w.location().hash().ok())
            .unwrap_or_default();
        chosen.set(sp_core::shell::settings_category(&hash));
    });
    on_cleanup(move || on_hash.remove());
    let choose = move |key: &'static str| {
        chosen.set(key);
        if let Some(w) = web_sys::window() {
            let _ = w.location().set_hash(key);
        }
    };

    view! {
        <div class="settings-page settings-layout">
            <nav class="settings-cats" data-testid="settings-cats">
                {sp_core::shell::SETTINGS_CATEGORIES
                    .into_iter()
                    .map(|(key, label)| {
                        view! {
                            <button
                                type="button"
                                class="settings-cat-btn"
                                class:on=move || chosen.get() == key
                                data-testid=format!("settings-cat-{key}")
                                on:click=move |_| choose(key)
                            >
                                {label}
                            </button>
                        }
                    })
                    .collect_view()}
            </nav>
            <div class="settings-body">
                <settings_form::SettingsForm loaded=loaded />
                <SettingsCat key="outputs">
                    <audio_outputs::AudioOutputs loaded=loaded />
                </SettingsCat>
                <SettingsCat key="connections">
                    <h2>"Hostitelia Resolume"</h2>
                    <resolume_hosts::ResolumeHosts />
                    <web_logout::WebLogout />
                </SettingsCat>
                <SettingsCat key="system">
                    <ui_usage_line::UiUsageLine />
                    <data_size_line::DataSizeLine />
                </SettingsCat>
            </div>
        </div>
    }
}
