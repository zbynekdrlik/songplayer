//! #364: the AirPlay block of `/zdielat` — an iPhone / iPad casts its
//! screen with sound to the share source. It says how to cast (the name
//! and the PIN the phone asks for, from `GET /api/v1/program` →
//! `share.airplay`, the app's one poll) and switches the receiver on or
//! off, names it and sets its PIN (the settings PATCH, sent on "Uložiť").
//! Testids: `share-airplay`, `share-airplay-status`, `share-airplay-enabled`,
//! `share-airplay-name`, `share-airplay-pin`, `share-airplay-save`,
//! `share-airplay-saved`.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos::task::spawn_local;
use sp_core::screen_share_airplay::{
    self as cfg, SETTING_AIRPLAY_ENABLED, SETTING_AIRPLAY_NAME, SETTING_AIRPLAY_PIN,
};

use crate::components::program::Program;

/// Slovak for a value the server would refuse.
fn refusal_sk(key: &str) -> &'static str {
    match key {
        SETTING_AIRPLAY_NAME => {
            "Názov: 1 až 40 znakov, bez úvodzoviek a spätnej lomky, nie na začiatku „-“."
        }
        SETTING_AIRPLAY_PIN => "PIN: štyri číslice (prázdne = vytvorí sa sám).",
        _ => "Hodnota sa nedá uložiť.",
    }
}

#[component]
pub fn AirplayPanel() -> impl IntoView {
    let program = expect_context::<Program>();
    let status = Memo::new(move |_| {
        program
            .state
            .with(|s| s.as_ref().and_then(|s| s.share.airplay.clone()))
    });
    let line = move || cfg::status_line_sk(status.get().as_ref());
    let reason = move || status.get().and_then(|s| s.reason).unwrap_or_default();

    let loaded = RwSignal::new(None::<bool>);
    let enabled = RwSignal::new(false);
    let name = RwSignal::new(String::new());
    let pin = RwSignal::new(String::new());
    // The PIN the page knows: loaded, or filled from the status last.
    let known = RwSignal::new(None::<String>);
    let message = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    spawn_local(async move {
        match crate::api::get::<HashMap<String, String>>("/api/v1/settings").await {
            Ok(s) => {
                let _ = enabled.try_set(cfg::enabled(
                    s.get(SETTING_AIRPLAY_ENABLED).map(String::as_str),
                ));
                let _ = name.try_set(s.get(SETTING_AIRPLAY_NAME).cloned().unwrap_or_default());
                let stored = s.get(SETTING_AIRPLAY_PIN).cloned().unwrap_or_default();
                let _ = known.try_set(Some(stored.clone()));
                let _ = pin.try_set(stored);
                let _ = loaded.try_set(Some(true));
            }
            Err(_) => {
                let _ = loaded.try_set(Some(false));
            }
        }
    });

    // A PIN the receiver made (the field was blank) comes back on the status:
    // it goes into the field ONCE, so the next save keeps it instead of
    // sending the blank again (which would make a new one), and a PIN the
    // operator blanks on purpose stays blank (`cfg::pin_to_fill`).
    Effect::new(move |_| {
        let made = status.with(|s| s.as_ref().and_then(|s| s.pin.clone()));
        if loaded.get_untracked() != Some(true) {
            return;
        }
        let fill = known.with_untracked(|k| {
            pin.with_untracked(|p| cfg::pin_to_fill(made.as_deref(), k.as_deref(), p))
        });
        if let Some(fill) = fill {
            known.set(Some(fill.clone()));
            pin.set(fill);
        }
    });

    let save = move |_| {
        if loaded.get_untracked() != Some(true) || busy.get_untracked() {
            return;
        }
        let mut body = HashMap::new();
        body.insert(
            SETTING_AIRPLAY_ENABLED.to_string(),
            enabled.get_untracked().to_string(),
        );
        body.insert(SETTING_AIRPLAY_NAME.to_string(), name.get_untracked());
        let sent_pin = pin.get_untracked();
        let shown_pin = status.with_untracked(|s| s.as_ref().and_then(|s| s.pin.clone()));
        body.insert(SETTING_AIRPLAY_PIN.to_string(), sent_pin.clone());
        for (k, v) in &body {
            if cfg::checked(k, v).is_err() {
                message.set(Some(refusal_sk(k).to_string()));
                return;
            }
        }
        busy.set(true);
        message.set(Some("Ukladám…".to_string()));
        spawn_local(async move {
            let text = match crate::api::patch_json_empty("/api/v1/settings", &body).await {
                Ok(()) => {
                    // the page knows the PIN it saved (for a blank one, the
                    // old PIN the status still shows): never filled back
                    // into a field the operator blanks
                    let _ = known.try_set(cfg::known_after_save(&sent_pin, shown_pin.as_deref()));
                    "Uložené — AirPlay sa o chvíľu prispôsobí.".to_string()
                }
                Err(e) => format!("Uloženie zlyhalo: {e}"),
            };
            let _ = message.try_set(Some(text));
            let _ = busy.try_set(false);
        });
    };

    view! {
        <div class="share-airplay" data-testid="share-airplay">
            <h3>"Z iPhonu alebo iPadu (AirPlay)"</h3>
            <p class="share-airplay-status" data-testid="share-airplay-status" title=reason>
                {line}
            </p>
            <label class="share-airplay-row">
                <input
                    type="checkbox"
                    data-testid="share-airplay-enabled"
                    prop:checked=move || enabled.get()
                    on:change=move |ev| enabled.set(event_target_checked(&ev))
                />
                " Prijímať AirPlay na Wi-Fi sály"
            </label>
            <label class="share-airplay-row">
                "Názov v telefóne "
                <input
                    type="text"
                    autocomplete="off"
                    placeholder=cfg::DEFAULT_AIRPLAY_NAME
                    data-testid="share-airplay-name"
                    prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))
                />
            </label>
            <label class="share-airplay-row">
                "PIN "
                <input
                    type="text"
                    inputmode="numeric"
                    autocomplete="off"
                    maxlength="4"
                    placeholder="vytvorí sa sám"
                    data-testid="share-airplay-pin"
                    prop:value=move || pin.get()
                    on:input=move |ev| pin.set(event_target_value(&ev))
                />
            </label>
            <button
                data-testid="share-airplay-save"
                prop:disabled=move || { loaded.get() != Some(true) || busy.get() }
                on:click=save
            >
                "Uložiť"
            </button>
            <p class="share-airplay-saved" data-testid="share-airplay-saved">
                {move || match loaded.get() {
                    Some(false) => "Nastavenia sa nenačítali — obnovte stránku.".to_string(),
                    _ => message.get().unwrap_or_default(),
                }}
            </p>
        </div>
    }
}
