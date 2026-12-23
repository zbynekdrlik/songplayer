//! #415: a web page in the Player's preview slot: its pictures, and the
//! mouse, the wheel and the keyboard to it (`web_page_view.js`). Built like
//! `preview_video.rs`; its sound is not in the browser, it plays where the
//! page plays.

use leptos::html::{Canvas, Textarea};
use leptos::prelude::*;
use sp_core::web_page::page_note;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/web_page_view.js")]
extern "C" {
    type WebPageView;

    #[wasm_bindgen(constructor)]
    fn new(
        canvas: &web_sys::HtmlCanvasElement,
        keys: &web_sys::HtmlTextAreaElement,
        path: String,
        clicked: bool,
        on_state: &JsValue,
    ) -> WebPageView;

    #[wasm_bindgen(method)]
    fn back(this: &WebPageView);

    #[wasm_bindgen(method)]
    fn reload(this: &WebPageView);

    #[wasm_bindgen(method)]
    fn open(this: &WebPageView);

    #[wasm_bindgen(method)]
    fn fullscreen(this: &WebPageView);

    #[wasm_bindgen(method)]
    fn destroy(this: &WebPageView);
}

type OnState = Closure<dyn Fn(String, String)>;

/// `plays`: it is what the presentation plays now, else it is only prepared.
/// `clicked`: a person opened it, it did not only follow the program.
#[component]
pub fn PageView(
    presentation: i64,
    item: i64,
    clicked: bool,
    #[prop(into)] plays: Signal<bool>,
    #[prop(into)] on_stop: Callback<()>,
) -> impl IntoView {
    let canvas = NodeRef::<Canvas>::new();
    let keys = NodeRef::<Textarea>::new();
    let state = RwSignal::new(("loading".to_string(), String::new()));
    let shown = StoredValue::new_local(None::<(WebPageView, OnState)>);
    Effect::new(move |_| {
        if shown.with_value(|s| s.is_some()) {
            return;
        }
        if let (Some(canvas), Some(keys)) = (canvas.get(), keys.get()) {
            let path = format!("/api/v1/presentations/{presentation}/items/{item}/web-page/view.ws");
            let told: OnState = Closure::new(move |name: String, reason: String| {
                let _ = state.try_set((name, reason));
            });
            let view = WebPageView::new(&canvas, &keys, path, clicked, told.as_ref());
            shown.set_value(Some((view, told)));
        }
    });
    on_cleanup(move || {
        shown.update_value(|s| {
            if let Some((view, _told)) = s.take() {
                view.destroy();
            }
        });
    });
    let tell = move |what: fn(&WebPageView)| {
        shown.with_value(|s| {
            if let Some((view, _)) = s {
                what(view);
            }
        });
    };
    let note = Memo::new(move |_| {
        state.with(|(name, reason)| page_note(name, Some(reason.as_str()).filter(|r| !r.is_empty())))
    });
    // Not in this hand: a click takes it.
    let away = Memo::new(move |_| state.with(|s| matches!(s.0.as_str(), "closed" | "waiting")));
    view! {
        <div class="page-view" data-testid="player-page" data-item=item>
            <div class="page-view-box">
                <canvas class="page-view-picture" data-testid="player-page-picture" width="16" height="9" node_ref=canvas></canvas>
                <textarea
                    class="page-view-keys"
                    data-testid="player-page-keys"
                    aria-label="Písanie do stránky"
                    autocomplete="off"
                    autocapitalize="off"
                    spellcheck="false"
                    rows="1"
                    node_ref=keys
                ></textarea>
                {move || note.get().map(|text| view! {
                    <span class="page-view-note" data-testid="player-page-note">{text}</span>
                })}
            </div>
            <div class="page-view-hint" data-testid="player-page-hint">
                {move || if plays.get() {
                    "Stránka hrá — klikaj a píš priamo do nej."
                } else {
                    "Príprava — stránka ešte nehrá, program sa nemení."
                }}
            </div>
            <div class="preview-controls">
                {move || away.get().then(|| view! {
                    <button type="button" class="preview-btn" data-testid="player-page-open" on:click=move |_| tell(WebPageView::open)>
                        "Otvoriť znova"
                    </button>
                })}
                <button type="button" class="preview-btn" data-testid="player-page-back" on:click=move |_| tell(WebPageView::back)>
                    "← Späť"
                </button>
                <button type="button" class="preview-btn" data-testid="player-page-reload" on:click=move |_| tell(WebPageView::reload)>
                    "⟳ Načítať znova"
                </button>
                <button
                    type="button"
                    class="preview-btn"
                    data-testid="player-page-type"
                    on:click=move |_| if let Some(keys) = keys.get_untracked() { let _ = keys.focus(); }
                >
                    "⌨ Písať"
                </button>
                <button type="button" class="preview-btn" data-testid="preview-fullscreen" on:click=move |_| tell(WebPageView::fullscreen)>
                    "⛶ Celá obrazovka"
                </button>
                <button type="button" class="preview-btn" data-testid="preview-stop" on:click=move |_| on_stop.run(())>
                    "⏹ Zastaviť náhľad"
                </button>
            </div>
        </div>
    }
}
