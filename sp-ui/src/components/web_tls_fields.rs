//! #404: Nastavenia "Pripojenia" — this node's own HTTPS: its public name,
//! the Cloudflare token its certificate is asked with, and one state line
//! read from `GET /api/v1/status` `web_tls` every 5 s while the page is open.
//! Saved with the form on change, each field sent only when it differs from
//! the value the page loaded; a value the server would refuse is refused here
//! in Slovak and blocks the form's save. The texts are
//! `sp_core::web_tls`'s.

use std::collections::HashMap;

use leptos::prelude::*;
use serde::Deserialize;
use sp_core::web_tls::{
    LINE_LOADING_SK, LINE_UNAVAILABLE_SK, NAME_LABEL_SK, NAME_TOOLTIP_SK, SETTING_ACME_CF_TOKEN,
    SETTING_WEB_TLS_NAME, TITLE_SK, TOKEN_LABEL_SK, TOKEN_TOOLTIP_SK, WebTlsStatus, line_sk,
    name_refusal, to_send, token_refusal,
};
use wasm_bindgen::prelude::*;

use crate::components::audio_faults::local;
use crate::store::{DashboardStore, poll_into};

#[wasm_bindgen]
extern "C" {
    /// The browser's clock, UTC ms.
    #[wasm_bindgen(js_namespace = Date, js_name = now)]
    fn date_now() -> f64;
}

/// What this page reads of the status; `None` from a server before #404.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct WebTlsRead {
    #[serde(default)]
    pub(crate) web_tls: Option<WebTlsStatus>,
}

/// The two fields: the stored values (their own keys only, `Memo`s) and what
/// is typed.
#[derive(Clone, Copy)]
pub(crate) struct WebTlsChoice {
    stored_name: Memo<Option<String>>,
    stored_token: Memo<Option<String>>,
    name: RwSignal<String>,
    token: RwSignal<String>,
}

impl WebTlsChoice {
    /// Read from `store.settings`; each field follows its stored value
    /// whenever it changes (a load, a save).
    pub(crate) fn new(store: DashboardStore) -> Self {
        let stored_of = move |key: &'static str| {
            Memo::new(move |_| store.settings.with(|s| s.get(key).cloned()))
        };
        let (stored_name, stored_token) = (
            stored_of(SETTING_WEB_TLS_NAME),
            stored_of(SETTING_ACME_CF_TOKEN),
        );
        let (name, token) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
        Effect::new(move |_| name.set(stored_name.get().unwrap_or_default()));
        Effect::new(move |_| token.set(stored_token.get().unwrap_or_default()));
        Self {
            stored_name,
            stored_token,
            name,
            token,
        }
    }

    /// Why the typed values cannot be saved (`None`: they can).
    pub(crate) fn refusal(self) -> Option<&'static str> {
        name_refusal(&self.name.get_untracked()).or(token_refusal(&self.token.get_untracked()))
    }

    /// Put each changed field into the save's body.
    pub(crate) fn add(self, body: &mut HashMap<String, String>) {
        for (key, stored, typed) in [
            (SETTING_WEB_TLS_NAME, self.stored_name, self.name),
            (SETTING_ACME_CF_TOKEN, self.stored_token, self.token),
        ] {
            let loaded = stored.get_untracked();
            if let Some(value) = to_send(loaded.as_deref(), &typed.get_untracked()) {
                body.insert(key.to_string(), value);
            }
        }
    }
}

/// The state line of one status answer.
fn line_of(read: Option<&WebTlsRead>) -> String {
    match read {
        None => LINE_LOADING_SK.to_string(),
        Some(WebTlsRead { web_tls: None }) => LINE_UNAVAILABLE_SK.to_string(),
        Some(WebTlsRead { web_tls: Some(s) }) => line_sk(
            s,
            (date_now() / 1000.0) as i64,
            s.not_after.map(|at| local(at * 1000)),
            s.next_attempt.map(|at| local(at * 1000)),
        ),
    }
}

#[component]
pub(crate) fn WebTlsFields(state: WebTlsChoice) -> impl IntoView {
    let read = RwSignal::new(None::<WebTlsRead>);
    let cancelled = RwSignal::new(false);
    on_cleanup(move || cancelled.set(true));
    Effect::new(move |_| poll_into("/api/v1/status", 5_000, cancelled, read));
    // The server's own words (English, technical) are the line's tooltip.
    let why = move || {
        read.with(|r| {
            r.as_ref()
                .and_then(|r| r.web_tls.as_ref())
                .and_then(|s| s.last_error.clone())
                .unwrap_or_default()
        })
    };
    let refused = move || {
        name_refusal(&state.name.get())
            .or(token_refusal(&state.token.get()))
            .unwrap_or("")
    };
    view! {
        <fieldset data-testid="settings-web-tls">
            <legend>{TITLE_SK}</legend>
            <label title=NAME_TOOLTIP_SK>
                {NAME_LABEL_SK}
                <input
                    type="text"
                    autocomplete="off"
                    data-testid="settings-web-tls-name"
                    prop:value=move || state.name.get()
                    on:input=move |ev| state.name.set(event_target_value(&ev))
                />
            </label>
            <label title=TOKEN_TOOLTIP_SK>
                {TOKEN_LABEL_SK}
                <input
                    type="password"
                    autocomplete="new-password"
                    data-testid="settings-web-tls-token"
                    prop:value=move || state.token.get()
                    on:input=move |ev| state.token.set(event_target_value(&ev))
                />
            </label>
            <span class="settings-error" data-testid="settings-web-tls-error">{refused}</span>
            <span class="settings-hint" data-testid="settings-web-tls-state" title=why>
                {move || read.with(|r| line_of(r.as_ref()))}
            </span>
            <span class="settings-hint">{NAME_TOOLTIP_SK}</span>
        </fieldset>
    }
}
