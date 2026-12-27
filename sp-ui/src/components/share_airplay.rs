//! #364: the phones on `/zdielat`: the switch and the PIN of all of them
//! with the AirPlay block, and [`AndroidPanel`], a guest's steps on an
//! Android phone (`share.rtsp`; testids `share-android`,
//! `share-android-status`, `share-android-steps`).
//!
//! The AirPlay block: an iPhone / iPad casts its screen with sound to the
//! share source. It says how to cast (the name and the PIN the phone asks for, from `GET /api/v1/program` →
//! `share.airplay`, the app's one poll) and switches the receiver on or
//! off, names it and sets its PIN (the settings PATCH of the fields that
//! changed, sent on "Uložiť"; the keys read back after it).
//! Testids: `share-airplay`, `share-airplay-status`, `share-airplay-enabled`,
//! `share-airplay-name`, `share-airplay-pin`, `share-airplay-save`,
//! `share-airplay-saved`.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos::task::spawn_local;
use sp_core::screen_share_airplay::{
    self as cfg, PanelValues, SETTING_AIRPLAY_ENABLED, SETTING_AIRPLAY_NAME, SETTING_AIRPLAY_PIN,
};
use sp_core::screen_share_rtsp as rtsp;

use crate::components::program::Program;

/// The AirPlay keys as the settings hold them.
async fn read_settings() -> Result<PanelValues, String> {
    let s = crate::api::get::<HashMap<String, String>>("/api/v1/settings").await?;
    Ok(PanelValues {
        enabled: cfg::enabled(s.get(SETTING_AIRPLAY_ENABLED).map(String::as_str)),
        name: s.get(SETTING_AIRPLAY_NAME).cloned().unwrap_or_default(),
        pin: s.get(SETTING_AIRPLAY_PIN).cloned().unwrap_or_default(),
    })
}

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
    // What the page last read from the settings: a save sends only the
    // fields that differ from it (#229).
    let read = RwSignal::new(PanelValues::default());
    let message = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    // a save whose read-back failed: the fields may not be what is stored
    let unread = RwSignal::new(false);

    // The fields show the AirPlay keys as stored: read at the start and
    // again after every save (a blank PIN saved with AirPlay on comes back
    // as the PIN the save made). Never from the status: the field is what
    // the operator typed or what the settings hold (#364 round 5).
    let apply = move |v: PanelValues| {
        let _ = enabled.try_set(v.enabled);
        let _ = name.try_set(v.name.clone());
        let _ = pin.try_set(v.pin.clone());
        let _ = read.try_set(v);
    };
    spawn_local(async move {
        match read_settings().await {
            Ok(v) => {
                apply(v);
                let _ = loaded.try_set(Some(true));
            }
            Err(_) => {
                let _ = loaded.try_set(Some(false));
            }
        }
    });

    let save = move |_| {
        if loaded.get_untracked() != Some(true) || busy.get_untracked() || unread.get_untracked() {
            return;
        }
        let now = PanelValues {
            enabled: enabled.get_untracked(),
            name: name.get_untracked(),
            pin: pin.get_untracked(),
        };
        let body: HashMap<String, String> =
            now.changes(&read.get_untracked()).into_iter().collect();
        if body.is_empty() {
            message.set(Some("Nič sa nezmenilo — nie je čo uložiť.".to_string()));
            return;
        }
        for (k, v) in &body {
            if cfg::checked(k, v).is_err() {
                message.set(Some(refusal_sk(k).to_string()));
                return;
            }
        }
        busy.set(true);
        message.set(Some("Ukladám…".to_string()));
        // busy until the read-back after the save has landed
        spawn_local(async move {
            let text = match crate::api::patch_json_empty("/api/v1/settings", &body).await {
                Ok(()) => match read_settings().await {
                    Ok(v) => {
                        apply(v);
                        "Uložené — príjem z telefónov sa o chvíľu prispôsobí.".to_string()
                    }
                    Err(_) => {
                        let _ = unread.try_set(true);
                        "Uložené, ale nastavenia sa nenačítali — obnovte stránku.".to_string()
                    }
                },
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
                    prop:disabled=move || busy.get()
                    prop:checked=move || enabled.get()
                    on:change=move |ev| enabled.set(event_target_checked(&ev))
                />
                " Prijímať telefóny (iPhone, iPad aj Android) na Wi-Fi sály"
            </label>
            <label class="share-airplay-row">
                "Názov v iPhone "
                <input
                    type="text"
                    autocomplete="off"
                    placeholder="prázdne = SongPlayer a meno sály"
                    data-testid="share-airplay-name"
                    prop:disabled=move || busy.get()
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
                    prop:disabled=move || busy.get()
                    prop:value=move || pin.get()
                    on:input=move |ev| pin.set(event_target_value(&ev))
                />
            </label>
            <button
                data-testid="share-airplay-save"
                prop:disabled=move || { loaded.get() != Some(true) || busy.get() || unread.get() }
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

#[component]
pub fn AndroidPanel() -> impl IntoView {
    let program = expect_context::<Program>();
    let status = Memo::new(move |_| {
        program
            .state
            .with(|s| s.as_ref().and_then(|s| s.share.rtsp.clone()))
    });
    // only the texts, so the counts moving every second redraw nothing
    let steps = Memo::new(move |_| status.with(|s| rtsp::steps_sk(s.as_ref())));
    let line = move || status.with(|s| rtsp::status_line_sk(s.as_ref()));
    let reason = move || status.get().and_then(|s| s.reason).unwrap_or_default();
    view! {
        <div class="share-airplay" data-testid="share-android">
            <h3>"Z telefónu s Androidom"</h3>
            <p class="share-airplay-status" data-testid="share-android-status" title=reason>
                {line}
            </p>
            <ol class="share-android-steps" data-testid="share-android-steps">
                {move || steps.get().into_iter().map(|s| view! { <li>{s}</li> }).collect_view()}
            </ol>
        </div>
    }
}
