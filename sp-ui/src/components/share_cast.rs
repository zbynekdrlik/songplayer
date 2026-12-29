//! #429 / #364: the block on `/zdielat` for a Windows notebook (Win+K) or an
//! Android phone: how to cast (`GET /api/v1/program` → `share.cast`, the
//! app's one poll) and the receiver's switch, saved when it is changed. The
//! name in the sender's list is the one of the AirPlay block above.
//! Testids: `share-cast`, `share-cast-status`, `share-cast-enabled`,
//! `share-cast-message`.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos::task::spawn_local;
use sp_core::screen_share_airplay::enabled as is_on;
use sp_core::screen_share_cast::{SETTING_CAST_ENABLED, status_line_sk};

use crate::components::program::Program;

async fn read_switch() -> Result<bool, String> {
    let s = crate::api::get::<HashMap<String, String>>("/api/v1/settings").await?;
    Ok(is_on(s.get(SETTING_CAST_ENABLED).map(String::as_str)))
}

#[component]
pub fn CastPanel() -> impl IntoView {
    let program = expect_context::<Program>();
    let status = Memo::new(move |_| {
        program
            .state
            .with(|s| s.as_ref().and_then(|s| s.share.cast.clone()))
    });
    let line = move || status_line_sk(status.get().as_ref());
    let reason = move || status.get().and_then(|s| s.reason).unwrap_or_default();

    let enabled = RwSignal::new(false);
    // Until the stored switch is read, and while a change is being saved.
    let busy = RwSignal::new(true);
    let message = RwSignal::new(String::new());
    spawn_local(async move {
        match read_switch().await {
            Ok(on) => {
                let _ = enabled.try_set(on);
                let _ = busy.try_set(false);
            }
            Err(_) => {
                let _ = message.try_set("Nastavenia sa nenačítali — obnovte stránku.".into());
            }
        }
    });
    let change = move |ev| {
        let on = event_target_checked(&ev);
        enabled.set(on);
        busy.set(true);
        message.set("Ukladám…".into());
        spawn_local(async move {
            let body = HashMap::from([(SETTING_CAST_ENABLED.to_string(), on.to_string())]);
            let text = match crate::api::patch_json_empty("/api/v1/settings", &body).await {
                Ok(()) => "Uložené.".to_string(),
                Err(e) => {
                    let _ = enabled.try_set(!on);
                    format!("Uloženie zlyhalo: {e}")
                }
            };
            let _ = message.try_set(text);
            let _ = busy.try_set(false);
        });
    };

    view! {
        <div class="share-airplay" data-testid="share-cast">
            <h3>"Z Windows notebooku alebo Androidu"</h3>
            <p class="share-airplay-status" data-testid="share-cast-status" title=reason>
                {line}
            </p>
            <label class="share-airplay-row">
                <input
                    type="checkbox"
                    data-testid="share-cast-enabled"
                    prop:disabled=move || busy.get()
                    prop:checked=move || enabled.get()
                    on:change=change
                />
                " Prijímať obraz z Windows (Win + K) a z Androidu"
            </label>
            <p class="share-airplay-saved" data-testid="share-cast-message">
                {move || message.get()}
            </p>
        </div>
    }
}
