//! #360: `/zdielat` — share this computer's screen, a tab or a window with
//! its sound as the program source "Zdieľanie NB" (design: #360 comment
//! 7487172530). Opened on the operator's notebook through the public
//! https address; no tab of its own (the Program control links here).
//!
//! The capture, the encoding and the socket are `screen_share.js`'s; this
//! page starts and stops it and shows the server's status line
//! (`sp_core::screen_share::status_line_sk`). Testids: `share-page`,
//! `share-start`, `share-stop`, `share-status`, `share-error`,
//! `share-choices`, `share-insecure`.

use leptos::prelude::*;
use sp_core::screen_share::{CHOICES_SK, INSECURE_SK, ShareStatus, status_line_sk};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/screen_share.js")]
extern "C" {
    type ShareCapture;

    #[wasm_bindgen(constructor)]
    fn new(on_status: &JsValue, on_error: &JsValue) -> ShareCapture;

    #[wasm_bindgen(method)]
    fn start(this: &ShareCapture);

    #[wasm_bindgen(method)]
    fn stop(this: &ShareCapture);

    fn share_supported() -> bool;

    fn share_secure() -> bool;
}

/// The capture and its two callbacks (kept alive while it runs).
struct Running {
    capture: ShareCapture,
    _on_status: Closure<dyn FnMut(String)>,
    _on_error: Closure<dyn FnMut(String)>,
}

#[component]
pub fn SharePage() -> impl IntoView {
    let secure = share_secure();
    let supported = share_supported();
    let status = RwSignal::new(None::<ShareStatus>);
    let error = RwSignal::new(None::<String>);
    let running = StoredValue::new_local(None::<Running>);
    let sharing = RwSignal::new(false);

    let stop = move || {
        running.update_value(|r| {
            if let Some(r) = r.take() {
                r.capture.stop();
            }
        });
        let _ = sharing.try_set(false);
        let _ = status.try_set(None);
    };
    on_cleanup(stop);

    let start = move |_| {
        let _ = error.try_set(None);
        let on_status = Closure::<dyn FnMut(String)>::new(move |text: String| {
            if text.is_empty() {
                let _ = sharing.try_set(false);
                let _ = status.try_set(None);
                return;
            }
            if let Ok(s) = serde_json::from_str::<ShareStatus>(&text) {
                let _ = status.try_set(Some(s));
            }
        });
        let on_error = Closure::<dyn FnMut(String)>::new(move |text: String| {
            let _ = error.try_set(Some(format!("Zdieľanie zlyhalo: {text}")));
            let _ = sharing.try_set(false);
        });
        let capture = ShareCapture::new(on_status.as_ref(), on_error.as_ref());
        capture.start();
        running.set_value(Some(Running {
            capture,
            _on_status: on_status,
            _on_error: on_error,
        }));
        sharing.set(true);
    };

    let line = move || match status.get() {
        Some(s) => status_line_sk(&s),
        None if sharing.get() => "Pripája sa…".to_string(),
        None => status_line_sk(&ShareStatus::default()),
    };

    view! {
        <section class="share-page" data-testid="share-page">
            <h2>"Zdieľať tento počítač"</h2>
            <p class="share-intro">
                "Obraz a zvuk tohto počítača pôjdu do SongPlayera ako zdroj „Zdieľanie NB“. Na program ho dáte v ovládaní Programu."
            </p>
            <p class="share-choices" data-testid="share-choices">{CHOICES_SK}</p>
            {(!secure).then(|| view! {
                <p class="share-insecure" data-testid="share-insecure">{INSECURE_SK}</p>
            })}
            {(secure && !supported).then(|| view! {
                <p class="share-insecure" data-testid="share-unsupported">
                    "Tento prehliadač zdieľanie nevie — použite Chrome."
                </p>
            })}
            <div class="share-buttons">
                <button
                    class="share-start"
                    data-testid="share-start"
                    prop:disabled=move || { !supported || sharing.get() }
                    on:click=start
                >
                    "Zdieľať obrazovku…"
                </button>
                <button
                    class="share-stop"
                    data-testid="share-stop"
                    prop:disabled=move || { !sharing.get() }
                    on:click=move |_| stop()
                >
                    "Zastaviť zdieľanie"
                </button>
            </div>
            <p class="share-status" data-testid="share-status">{line}</p>
            <p class="share-error" data-testid="share-error">
                {move || error.get().unwrap_or_default()}
            </p>
        </section>
    }
}
