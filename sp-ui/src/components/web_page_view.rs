//! #415: a web page in the Player's preview slot: its pictures, and the
//! mouse, the wheel and the keyboard to it (`web_page_view.js`). Built like
//! `preview_video.rs`; its sound is not in the browser, it plays where the
//! page plays.

use leptos::html::{Canvas, Textarea};
use leptos::prelude::*;
use serde::Deserialize;
use sp_core::web_page::page_note;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;

use super::web_page_ask::{Asked, Files, PageAsk};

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
        on_news: &JsValue,
    ) -> WebPageView;

    #[wasm_bindgen(method)]
    fn copy(this: &WebPageView);

    #[wasm_bindgen(method)]
    fn answer(this: &WebPageView, ask: f64, answer: &str);

    #[wasm_bindgen(method)]
    fn choose(this: &WebPageView, ask: f64, many: bool, accept: &str);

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
type OnNews = Closure<dyn Fn(String)>;

/// What `web_page_view.js` tells beside the page's state.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum News {
    /// Whether a text is marked in the page; `cut`: only its start came.
    Marked {
        any: bool,
        cut: bool,
    },
    /// The marked text went to the clipboard, or did not.
    Copied {
        ok: bool,
    },
    /// Files were chosen for a question that is over.
    Late,
    /// The files for the page: they go to the server, or did not.
    Files(Files),
    Ask(Asked),
    AskOver,
}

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
    let shown = StoredValue::new_local(None::<(WebPageView, OnState, OnNews)>);
    // A text is marked, and only its start came.
    let marked = RwSignal::new((false, false));
    let copied = RwSignal::new("");
    let asked = RwSignal::new(None::<Asked>);
    let files = RwSignal::new(Files::default());
    let heard = move |news: News| match news {
        News::Late => {
            let _ = copied.try_set("Stránka už na súbor nečaká.");
        }
        News::Files(now) => {
            let _ = files.try_set(now);
        }
        News::Ask(ask) => {
            let _ = files.try_set(Files::default());
            let _ = asked.try_set(Some(ask));
        }
        News::AskOver => {
            let _ = asked.try_set(None);
        }
        News::Marked { any, cut } => {
            let _ = marked.try_set((any, cut));
            let _ = copied.try_set("");
        }
        News::Copied { ok } => {
            let cut = marked.try_get_untracked().is_some_and(|m| m.1);
            let _ = copied.try_set(match (ok, cut) {
                (true, false) => "Skopírované.",
                (true, true) => "Text je pridlhý, skopíroval sa jeho začiatok.",
                (false, _) => "Kopírovanie sa nepodarilo.",
            });
        }
    };
    Effect::new(move |_| {
        if shown.with_value(|s| s.is_some()) {
            return;
        }
        if let (Some(canvas), Some(keys)) = (canvas.get(), keys.get()) {
            let path =
                format!("/api/v1/presentations/{presentation}/items/{item}/web-page/view.ws");
            let told: OnState = Closure::new(move |name: String, reason: String| {
                let _ = state.try_set((name, reason));
            });
            let news: OnNews = Closure::new(move |news: String| {
                if let Ok(news) = serde_json::from_str(&news) {
                    heard(news);
                }
            });
            let view =
                WebPageView::new(&canvas, &keys, path, clicked, told.as_ref(), news.as_ref());
            shown.set_value(Some((view, told, news)));
        }
    });
    on_cleanup(move || {
        shown.update_value(|s| {
            if let Some((view, ..)) = s.take() {
                view.destroy();
            }
        });
    });
    let tell = move |what: fn(&WebPageView)| {
        shown.with_value(|s| {
            if let Some((view, ..)) = s {
                what(view);
            }
        });
    };
    let note = Memo::new(move |_| {
        state
            .with(|(name, reason)| page_note(name, Some(reason.as_str()).filter(|r| !r.is_empty())))
    });
    let on_answer = Callback::new(move |(ask, answer): (u64, String)| {
        shown.with_value(|s| {
            if let Some((view, ..)) = s {
                view.answer(ask as f64, &answer);
            }
        });
    });
    let on_choose = Callback::new(move |(ask, many, accept): (u64, bool, String)| {
        shown.with_value(|s| {
            if let Some((view, ..)) = s {
                view.choose(ask as f64, many, &accept);
            }
        });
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
                {move || asked.get().map(|asked| view! { <PageAsk asked files on_answer on_choose /> })}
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
                <button
                    type="button"
                    class="preview-btn"
                    data-testid="player-page-copy"
                    title="Skopíruje text označený na stránke (aj Ctrl+C)"
                    disabled=move || !marked.get().0
                    on:click=move |_| tell(WebPageView::copy)
                >
                    "⧉ Kopírovať označené"
                </button>
                <span class="page-view-copied" role="status" data-testid="player-page-copied">{move || copied.get()}</span>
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
