//! #415: Nastavenia "Pripojenia" — sign out of every web page of the
//! presentations at once. It asks first, in the page: the pages that are
//! loaded, the one on the program too, load again without their logins.

use leptos::prelude::*;

use crate::api;

const QUESTION_SK: &str = "Zmažú sa prihlásenia do všetkých webových stránok v prezentáciách. \
    Stránky, ktoré sú otvorené alebo práve hrajú, sa načítajú znova. Naozaj odhlásiť?";

#[component]
pub fn WebLogout() -> impl IntoView {
    let asks = RwSignal::new(false);
    let runs = RwSignal::new(false);
    let told = RwSignal::new(String::new());
    let sign_out = move |_| {
        asks.set(false);
        runs.set(true);
        told.set("Odhlasuje sa…".to_string());
        leptos::task::spawn_local(async move {
            let done =
                api::send_json_told(false, "/api/v1/web-pages/logout", &serde_json::json!({}))
                    .await;
            let _ = told.try_set(match done {
                Ok(()) => "Odhlásené zo všetkých stránok.".to_string(),
                Err(why) => why,
            });
            let _ = runs.try_set(false);
        });
    };
    view! {
        <h2>"Webové stránky"</h2>
        <p class="settings-hint">"Prihlásenia do stránok v prezentáciách zostávajú uložené v tomto počítači."</p>
        <div class="web-logout">
            {move || if asks.get() {
                view! {
                    <p data-testid="web-logout-question">{QUESTION_SK}</p>
                    <button type="button" class="preview-btn" data-testid="web-logout-yes" on:click=sign_out>"Odhlásiť"</button>
                    <button type="button" class="preview-btn" data-testid="web-logout-no" on:click=move |_| asks.set(false)>"Zrušiť"</button>
                }.into_any()
            } else {
                view! {
                    <button
                        type="button"
                        class="preview-btn"
                        data-testid="web-logout"
                        disabled=move || runs.get()
                        on:click=move |_| {
                            told.set(String::new());
                            asks.set(true);
                        }
                    >
                        "Odhlásiť zo všetkých stránok"
                    </button>
                }.into_any()
            }}
            <span role="status" data-testid="web-logout-told">{move || told.get()}</span>
        </div>
    }
}
