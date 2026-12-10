//! #376: the "Strih" row under a presentation's Player: where the item
//! starts and ends, and how long it fades in and out.
//!
//! Each point is typed (`1:23`, a tenth as `1:23,5`; empty = none), set from
//! the position the Player shows ("Začiatok tu" / "Koniec tu", only while
//! this very item is the one in the Player) and cleared by ✕. A change is
//! saved at once and applies at the item's next play. The rules and the texts
//! are `sp_core::presentation_trim`, the server's own.

use leptos::prelude::*;
use serde::Serialize;
use sp_core::presentation_trim::{
    MAX_FADE_MS, Part, Trim, format_point, format_seconds, parse_point, tile_points,
};
use sp_core::seek_model::format_position;

use crate::api;

/// The item the row is for.
#[derive(Debug, Clone, PartialEq)]
pub struct TrimItem {
    pub presentation: i64,
    pub id: i64,
    pub title: String,
    pub length_ms: u64,
    pub part: Part,
}

const NO_TIME: &str = "Zadaj čas ako 1:23 alebo 1:23,5.";

/// `here` = the position the Player shows while it holds this item.
#[component]
pub fn PresentationTrim(
    item: Memo<Option<TrimItem>>,
    here: Signal<Option<u64>>,
    status: RwSignal<String>,
    on_saved: Callback<()>,
) -> impl IntoView {
    // Saved first, then read again: a refusal is told on the page's line.
    let put = move |path: String, body: serde_json::Value| {
        leptos::task::spawn_local(async move {
            let saved = api::put_json_empty(&path, &body).await;
            let text = saved.map_or_else(|e| format!("Uloženie zlyhalo: {e}"), |()| String::new());
            let _ = status.try_set(text);
            on_saved.run(());
        });
    };
    move || {
        item.get().map(|it| {
            let TrimItem {
                presentation,
                id,
                title,
                length_ms,
                part,
            } = it;
            let base = format!("/api/v1/presentations/{presentation}/items/{id}");
            // The points as last asked: a second change right after the first
            // builds on it, not on the item read before it.
            let points = RwSignal::new(part.trim);
            let trim_path = format!("{base}/trim");
            let set = Callback::new(move |asked: Trim| match asked.checked(Some(length_ms)) {
                Ok(trim) => {
                    points.set(trim);
                    put(trim_path.clone(), body(&trim));
                }
                Err(why) => status.set(why.text_sk().to_string()),
            });
            let fade_path = format!("{base}/fade");
            let on_fade = move |ev: leptos::ev::Event| {
                let typed = parse_point(&event_target_value(&ev)).filter(|ms| *ms <= MAX_FADE_MS);
                let Some(fade_ms) = typed else {
                    status.set("Prelínanie je 0 až 10 sekúnd.".to_string());
                    retype(&ev, &format_seconds(part.fade_ms));
                    return;
                };
                #[derive(Serialize)]
                struct Fade {
                    fade_ms: u64,
                }
                put(fade_path.clone(), body(&Fade { fade_ms }));
            };
            view! {
                <div class="pres-trim" data-testid="presentation-trim" data-item=id.to_string()>
                    <div class="pres-trim-head">
                        <span class="pres-trim-title">"Strih: " {title}</span>
                        <span class="pres-trim-sum" data-testid="presentation-trim-sum">
                            {move || tile_points(points.get(), length_ms)
                                .unwrap_or_else(|| format!("hrá celé ({})", format_position(length_ms)))}
                        </span>
                    </div>
                    <Point
                        label="Začiatok"
                        here_label="Začiatok tu"
                        testid="presentation-trim-start"
                        none="0:00"
                        value=Signal::derive(move || points.get().start_ms)
                        here=here
                        status=status
                        set=Callback::new(move |start_ms| {
                            set.run(Trim { start_ms, ..points.get_untracked() })
                        })
                    />
                    <Point
                        label="Koniec"
                        here_label="Koniec tu"
                        testid="presentation-trim-end"
                        none=format_position(length_ms)
                        value=Signal::derive(move || points.get().end_ms)
                        here=here
                        status=status
                        set=Callback::new(move |end_ms| {
                            set.run(Trim { end_ms, ..points.get_untracked() })
                        })
                    />
                    <label class="pres-trim-point">
                        <span class="pres-trim-label">"Prelínanie"</span>
                        <input
                            class="pres-input pres-trim-time"
                            type="text"
                            inputmode="decimal"
                            autocomplete="off"
                            title="Koľko sekúnd sa obraz a zvuk rozsvieti na začiatku a stíši na konci (0 = vôbec)"
                            data-testid="presentation-trim-fade"
                            prop:value=format_seconds(part.fade_ms)
                            on:change=on_fade
                        />
                        <span class="pres-trim-unit">"s na začiatku aj na konci"</span>
                    </label>
                </div>
            }
        })
    }
}

/// A body of plain numbers always serialises.
fn body(value: &impl Serialize) -> serde_json::Value {
    serde_json::to_value(value).unwrap_or_default()
}

/// Put `text` back into the field `ev` came from.
fn retype(ev: &leptos::ev::Event, text: &str) {
    event_target::<web_sys::HtmlInputElement>(ev).set_value(text);
}

/// One point: typed, set from the Player, cleared. A point `set` refuses
/// leaves the field as it was.
#[component]
fn Point(
    label: &'static str,
    here_label: &'static str,
    testid: &'static str,
    /// What the field reads with no point set.
    #[prop(into)]
    none: String,
    value: Signal<Option<u64>>,
    here: Signal<Option<u64>>,
    status: RwSignal<String>,
    set: Callback<Option<u64>>,
) -> impl IntoView {
    let shown = move || value.get_untracked().map(format_point).unwrap_or_default();
    let on_change = move |ev: leptos::ev::Event| {
        let text = event_target_value(&ev);
        let typed = match text.trim() {
            "" => Some(None),
            text => parse_point(text).map(Some),
        };
        match typed {
            Some(point) => set.run(point),
            None => status.set(NO_TIME.to_string()),
        }
        // The point as it is kept ("75" reads 1:15), the old one if refused.
        retype(&ev, &shown());
    };
    view! {
        <div class="pres-trim-point">
            <label class="pres-trim-typed">
                <span class="pres-trim-label">{label}</span>
                <input
                    class="pres-input pres-trim-time"
                    type="text"
                    inputmode="text"
                    autocomplete="off"
                    placeholder=none
                    data-testid=testid
                    prop:value=move || value.get().map(format_point).unwrap_or_default()
                    on:change=on_change
                />
            </label>
            <button
                type="button"
                class="pres-btn"
                data-testid=format!("{testid}-here")
                title="Podľa miesta, kde je prehrávač"
                prop:disabled=move || here.get().is_none()
                on:click=move |_| {
                    if let Some(ms) = here.get_untracked() {
                        set.run(Some(ms));
                    }
                }
            >
                {here_label}
            </button>
            <button
                type="button"
                class="pres-btn pres-btn-ghost pres-trim-clear"
                data-testid=format!("{testid}-clear")
                title="Zrušiť"
                prop:disabled=move || value.get().is_none()
                on:click=move |_| {
                    set.run(None);
                }
            >
                "✕"
            </button>
        </div>
    }
}
