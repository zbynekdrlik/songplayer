//! #360: `/zdielat` — share this computer's screen, a tab or a window with
//! its sound as the program source "Zdieľanie NB" (design: #360 comment
//! 7487172530). Opened on the operator's notebook through the public
//! https address; no tab of its own (the Program control links here).
//!
//! The capture, the encoding and the socket are `screen_share.js`'s; this
//! page starts and stops it and shows the server's status line
//! (`sp_core::screen_share::status_line_sk`). Testids: `share-page`,
//! `share-start`, `share-stop`, `share-status`, `share-error`,
//! `share-choices`, `share-insecure`, `share-sound-note`.
//!
//! #360 owner trial #2: the page cuts the share to program itself, so one
//! tab does it all. It polls `GET /api/v1/program` (`store::poll_into`) and
//! cuts through the Program control's ONE cut path
//! (`program_control::cut_source`, `POST /api/v1/program/cut`):
//! `share-cut-on` "Dať na program" while THIS page's share is connected and
//! the share is not on program; `share-cut-back` "Späť na program: <name>"
//! while the share is on program (also after the share stopped), to the
//! last other source this page saw on program, else Blank
//! (`sp_core::screen_share::{remember_back, cut_back_target}`). Testids:
//! `share-program`, `share-program-state`, `share-cut-on`,
//! `share-cut-back`, `share-program-error`.

use leptos::prelude::*;
use leptos::task::spawn_local;
use sp_core::config::PROGRAM_SHARE_ID;
use sp_core::screen_share::{
    CHOICES_SK, INSECURE_SK, SOUND_NOTE_SK, ShareStatus, cut_back_label_sk, cut_back_target,
    program_line_sk, remember_back, status_line_sk,
};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;

use crate::components::program_control::{ProgramState, cut_source, source_name};
use crate::store::{DashboardStore, poll_into};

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

    // #360 trial #2: the program, polled, and the cut from this page.
    let store = use_context::<DashboardStore>();
    let program = RwSignal::new(ProgramState::default());
    let program_error = RwSignal::new(None::<String>);
    let cancelled = RwSignal::new(false);
    on_cleanup(move || cancelled.set(true));
    let _poll = Effect::new(move |_| {
        poll_into("/api/v1/program", 1_000, cancelled, program);
    });
    // Memos, so an unchanged poll never touches the block.
    let on_program = Memo::new(move |_| program.get().source);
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
        let name = match store {
            Some(st) => st
                .playlists
                .with(|all| source_name(Some(back_target.get()), all)),
            None => source_name(Some(back_target.get()), &[]),
        };
        cut_back_label_sk(&name)
    };
    let cut = move |id: i64| {
        spawn_local(async move {
            match cut_source(id).await {
                Ok(state) => {
                    let _ = program.try_set(state);
                    let _ = program_error.try_set(None);
                }
                Err(line) => {
                    let _ = program_error.try_set(Some(line));
                }
            }
        });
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
                "Obraz a zvuk tohto počítača pôjdu do SongPlayera ako zdroj „Zdieľanie NB“. Na program ho dáte tu, alebo v ovládaní Programu."
            </p>
            <p class="share-choices" data-testid="share-choices">{CHOICES_SK}</p>
            <p class="share-sound-note" data-testid="share-sound-note">{SOUND_NOTE_SK}</p>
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
            <div class="share-program" data-testid="share-program">
                <p
                    class="share-program-state"
                    class:share-program-on=move || share_on_program.get()
                    data-testid="share-program-state"
                >
                    {move || program_line_sk(on_program.get())}
                </p>
                <Show when=move || { connected.get() && !share_on_program.get() }>
                    <button
                        class="share-cut-on"
                        data-testid="share-cut-on"
                        title="Strih na program — obraz a zvuk tohto počítača"
                        on:click=move |_| cut(PROGRAM_SHARE_ID)
                    >
                        "Dať na program"
                    </button>
                </Show>
                <Show when=move || share_on_program.get()>
                    <button
                        class="share-cut-back"
                        data-testid="share-cut-back"
                        data-source=move || back_target.get().to_string()
                        on:click=move |_| cut(back_target.get_untracked())
                    >
                        {back_label}
                    </button>
                </Show>
                <p class="share-program-error" data-testid="share-program-error">
                    {move || program_error.get().unwrap_or_default()}
                </p>
            </div>
        </section>
    }
}
