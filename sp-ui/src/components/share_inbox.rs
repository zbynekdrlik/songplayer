//! #362: Android "Zdieľať → SongPlayer" (Web Share Target). The service
//! worker (`sw.js`) keeps a share's files and opens `/prezentacie?share=1`;
//! this banner offers them to the selected presentation, and the page sends
//! them in its own 8 MiB parts (the share never reaches the server whole:
//! Cloudflare caps a body at 100 MB).

use leptos::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/share_inbox.js")]
extern "C" {
    fn share_load(done: &JsValue);
    fn share_file(i: u32) -> Option<web_sys::File>;
    fn share_clear();
}

/// Whether this page was opened by a share (`?share=1`).
fn opened_by_share() -> bool {
    web_sys::window()
        .and_then(|w| w.location().search().ok())
        .is_some_and(|q| q.trim_start_matches('?').split('&').any(|p| p == "share=1"))
}

/// Drop `?share=1` from the address, so a reload offers nothing again.
fn forget_share_in_url() {
    if let Some(w) = web_sys::window()
        && let Ok(h) = w.history()
    {
        let _ = h.replace_state_with_url(&JsValue::NULL, "", Some("/prezentacie"));
    }
}

/// The shared files waiting, and the button that adds them to `target`
/// (`None` = no presentation picked yet). `on_add` sends them.
#[component]
pub fn ShareInbox(
    target: Signal<Option<String>>,
    on_add: Callback<Vec<web_sys::File>>,
) -> impl IntoView {
    let count = RwSignal::new(0_u32);
    if opened_by_share() {
        let done = Closure::<dyn FnMut(u32)>::new(move |n: u32| {
            let _ = count.try_set(n);
        });
        share_load(done.as_ref());
        done.forget();
    }
    let add = move |_| {
        let files: Vec<web_sys::File> = (0..count.get_untracked()).filter_map(share_file).collect();
        share_clear();
        forget_share_in_url();
        count.set(0);
        on_add.run(files);
    };
    let dismiss = move |_| {
        share_clear();
        forget_share_in_url();
        count.set(0);
    };
    view! {
        <Show when=move || { count.get() > 0 }>
            <div class="pres-share" data-testid="share-inbox">
                <span class="pres-share-text" data-testid="share-inbox-text">
                    {move || match target.get() {
                        Some(name) => format!("Zdieľané súbory ({}) — pridať do „{}“?", count.get(), name),
                        None => format!("Zdieľané súbory ({}) — najprv vytvor prezentáciu vľavo.", count.get()),
                    }}
                </span>
                <button
                    class="pres-btn pres-btn-primary"
                    data-testid="share-inbox-add"
                    prop:disabled=move || target.get().is_none()
                    on:click=add
                >
                    "Pridať"
                </button>
                <button class="pres-btn pres-btn-ghost" data-testid="share-inbox-dismiss" on:click=dismiss>
                    "Zahodiť"
                </button>
            </div>
        </Show>
    }
}
