//! #360: `/zdielat` — share this computer's screen, a tab or a window with
//! its sound as the program source "Zdieľanie NB" (design: #360 comment
//! 7487172530). Opened on the operator's notebook through the public
//! https address; no tab of its own (the Program page links here).
//!
//! The capture, the encoding and the socket are `screen_share.js`'s; this
//! page starts and stops it and shows the server's status line
//! (`sp_core::screen_share::status_line_sk`). Testids: `share-page`,
//! `share-start`, `share-stop`, `share-status`, `share-error`,
//! `share-choices`, `share-insecure`, `share-https-link`, `share-sound-note`.
//!
//! #404: on a page that is no secure context the text names this node's own
//! https address (`web_tls.name` on the status), with a link to it.
//!
//! #360 owner trial #2: the page cuts the share to program itself, so one
//! tab does it all, with the app's one program state and cut button
//! (`components::program`, #379; a refused cut reads under the program bar):
//! `share-cut-on` "Dať na program" while THIS page's share is connected and
//! the share is not on program; `share-cut-back` "Späť na program: <name>"
//! while the share is on program (also after the share stopped), to the
//! last other source this page saw on program, else Blank
//! (`sp_core::screen_share::{remember_back, cut_back_target}`). Testids:
//! `share-program`, `share-program-state`, `share-cut-on`,
//! `share-cut-back` (neutral, never red: neither's source is on program).
//!
//! #364: under it the AirPlay block (`components::share_airplay`): an
//! iPhone / iPad shares through the same source.

use leptos::prelude::*;
use sp_core::config::PROGRAM_SHARE_ID;
use sp_core::screen_share::{
    CHOICES_SK, SOUND_NOTE_SK, ShareStatus, cut_back_label_sk, cut_back_target, insecure_sk,
    program_line_sk, remember_back, status_line_sk,
};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;

use crate::components::program::{CutButton, Program, source_name};
use crate::components::share_airplay::AirplayPanel;
use crate::components::share_cast::CastPanel;
use crate::components::web_tls_fields::WebTlsRead;
use crate::store::DashboardStore;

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
    // #404: the node's https name, asked only where the page needs it.
    let https_name = RwSignal::new(None::<String>);
    if !secure {
        leptos::task::spawn_local(async move {
            if let Ok(read) = crate::api::get::<WebTlsRead>("/api/v1/status").await {
                let _ = https_name.try_set(read.web_tls.and_then(|s| s.name));
            }
        });
    }

    // #360 trial #2: what is on program, and the cut from this page.
    let store = expect_context::<DashboardStore>();
    let on_program = expect_context::<Program>().source;
    // Memos, so an unchanged poll never touches the block.
    let share_on_program = Memo::new(move |_| on_program.get() == Some(PROGRAM_SHARE_ID));
    let connected = Memo::new(move |_| status.get().is_some_and(|s| s.connected));
    // The last other source seen on program: where "back" goes.
    let remembered = RwSignal::new(None::<i64>);
    Effect::new(move |_| {
        let now = on_program.get();
        let next = remember_back(remembered.get_untracked(), now);
        if next != remembered.get_untracked() {
            remembered.set(next);
        }
    });
    let back_target = Memo::new(move |_| cut_back_target(remembered.get()));
    let back_label = move || {
        let name = store
            .playlists
            .with(|all| source_name(Some(back_target.get()), all));
        cut_back_label_sk(&name)
    };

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
                "Obraz a zvuk tohto počítača pôjdu do MediaPlayera ako zdroj „Zdieľanie NB“. Na program ho dáte tu, alebo v lište Programu hore."
            </p>
            <p class="share-choices" data-testid="share-choices">{CHOICES_SK}</p>
            <p class="share-sound-note" data-testid="share-sound-note">{SOUND_NOTE_SK}</p>
            {(!secure).then(|| view! {
                <p class="share-insecure" data-testid="share-insecure">
                    {move || insecure_sk(https_name.get().as_deref())}
                </p>
                {move || https_name.get().map(|name| {
                    let url = sp_core::web_tls::https_url(&name, "/zdielat");
                    let href = url.clone();
                    view! {
                        <p><a data-testid="share-https-link" href=href>{url}</a></p>
                    }
                })}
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
            <div class="share-program" data-testid="share-program">
                <p
                    class="share-program-state"
                    class:share-program-on=move || share_on_program.get()
                    data-testid="share-program-state"
                >
                    {move || program_line_sk(on_program.get())}
                </p>
                <Show when=move || { connected.get() && !share_on_program.get() }>
                    <CutButton source=PROGRAM_SHARE_ID testid="share-cut-on" class="cut-main"
                        title="Strih na program — obraz a zvuk tohto počítača">
                        "Dať na program"
                    </CutButton>
                </Show>
                <Show when=move || share_on_program.get()>
                    <CutButton source=back_target testid="share-cut-back" class="cut-main">
                        {back_label}
                    </CutButton>
                </Show>
            </div>
            <AirplayPanel/>
            <CastPanel/>
        </section>
    }
}
