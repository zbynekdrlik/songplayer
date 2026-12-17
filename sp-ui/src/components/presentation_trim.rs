//! #376: the "Strih" row in a presentation's Player: where the item
//! starts and ends, and how long it fades in and out. #392 gap 2: and the
//! item's own transition INTO it ("Prechod do položky"), a photo's too (a
//! photo's row has only that field and gap 3's). #392 gap 3: and how its
//! pictures are placed on every output ("Prispôsobenie": the whole picture,
//! the target filled and cut, or stretched), a photo's and a video's; a
//! sound's picture is black, so its row has none.
//!
//! Each point is typed (`1:23`, a tenth as `1:23,5`; empty = none), set from
//! the position the Player shows ("Začiatok tu" / "Koniec tu", only while the
//! Player holds this item's file) and cleared by ✕. A change is saved at once
//! and applies at the item's next play. The rules and the texts are
//! `sp_core::presentation_trim`, the server's own.
//!
//! The row stays mounted while its item is the same one: a save or the page's
//! 2 s read changes values in it, never the field being typed into.

use leptos::prelude::*;
use serde::Serialize;
use sp_core::presentation_slideshow::{
    ITEM_TRANSITION_LABEL_SK, ITEM_TRANSITION_TOOLTIP_SK, item_transition_placeholder,
    item_transition_shown, item_transition_typed,
};
use sp_core::presentation_trim::{
    END_HOLD_LABEL_SK, END_HOLD_TOOLTIP_SK, ITEM_PLACES, MAX_FADE_MS, PLACE_LABEL_SK,
    PLACE_NEXT_PLAY_SK, PLACE_TOOLTIP_SK, Part, Trim, format_point, format_seconds, parse_point,
    place_label_sk, place_name, place_of_name, tile_points,
};
use sp_core::seek_model::format_position;

/// The item the row is for.
#[derive(Debug, Clone, PartialEq)]
pub struct TrimItem {
    pub presentation: i64,
    pub id: i64,
    pub title: String,
    /// 0 for a photo (no points, no fade: only the transition).
    pub length_ms: u64,
    pub part: Part,
    /// #392 gap 2: its own transition into it (`None` = the presentation's).
    pub xfade: Option<u64>,
    /// The presentation's transition (the empty field's placeholder).
    pub presentation_xfade_ms: u64,
    /// A sound: its picture is black, so its end holds nothing (#392 gap 5).
    pub sound: bool,
}

/// A change to store: a PUT of `body`; `failed` gets the reason.
#[derive(Clone)]
pub struct Save {
    pub item: i64,
    pub path: String,
    pub body: serde_json::Value,
    pub failed: Callback<String>,
}

const NO_TIME: &str = "Zadaj čas ako 1:23 alebo 1:23,5.";

/// `here` = the position the Player shows while it holds this item's file;
/// `save` = the page's queue of the item's changes (in order, one at a time).
#[component]
pub fn PresentationTrim(
    item: Memo<Option<TrimItem>>,
    here: Signal<Option<u64>>,
    save: Callback<Save>,
) -> impl IntoView {
    // What the row is built from; its points and fade are only values in it.
    let row = Memo::new(move |_| {
        item.get()
            .map(|it| (it.presentation, it.id, it.title, it.length_ms, it.sound))
    });
    let stored = move || item.get().map(|it| it.part).unwrap_or_default();
    let stored_x = move || item.get().and_then(|it| it.xfade);
    let placeholder = Memo::new(move |_| {
        item_transition_placeholder(item.get().map_or(0, |it| it.presentation_xfade_ms))
    });
    move || {
        row.get().map(|(presentation, id, title, length_ms, sound)| {
            let base = format!("/api/v1/presentations/{presentation}/items/{id}");
            // As last asked; the stored value takes over when the page reads
            // it (it reads none from before a save, `presentations.rs`).
            let asked = RwSignal::new(untrack(stored));
            Effect::new(move |_| asked.set(stored()));
            let asked_x = RwSignal::new(untrack(stored_x));
            Effect::new(move |_| asked_x.set(stored_x()));
            // #392 gap 5: the video's end (in the part, as stored).
            let held = Memo::new(move |_| asked.get().hold_end);
            // #392 gap 3: the item's placement (in the part, as stored).
            let placed = Memo::new(move |_| asked.get().place);
            let note = RwSignal::new(String::new());
            let store = {
                let base = base.clone();
                move |what: &str, body: serde_json::Value| {
                    note.set(String::new());
                    save.run(Save {
                        item: id,
                        path: format!("{base}/{what}"),
                        body,
                        failed: Callback::new(move |why| {
                            let _ = note.try_set(format!("Uloženie zlyhalo: {why}"));
                            if let Some(Some(it)) = item.try_get_untracked() {
                                let _ = asked.try_set(it.part);
                                let _ = asked_x.try_set(it.xfade);
                            }
                        }),
                    });
                }
            };
            let store_trim = store.clone();
            let store_x = store.clone();
            let store_end = store.clone();
            let store_fit = store.clone();
            let set = Callback::new(move |wanted: Trim| match wanted.checked(Some(length_ms)) {
                Ok(trim) => {
                    asked.update(|part| part.trim = trim);
                    store_trim("trim", body(&trim));
                }
                Err(why) => note.set(why.text_sk().to_string()),
            });
            let points = move || asked.get().trim;
            // A Memo, as each point's field: `asked` is set again by every
            // read of the presentation (the save's own, the 2 s poll, another
            // tab's change), and a plain closure wrote "2,5" over a "11"
            // still being typed, so its Enter changed nothing and the refusal
            // never showed (CI 11.12.2026).
            let fade_shown = Memo::new(move |_| format_seconds(asked.get().fade_ms));
            let on_fade = move |ev: leptos::ev::Event| {
                let typed = parse_point(&event_target_value(&ev)).filter(|ms| *ms <= MAX_FADE_MS);
                match typed {
                    Some(fade_ms) => {
                        #[derive(Serialize)]
                        struct Fade {
                            fade_ms: u64,
                        }
                        asked.update(|part| part.fade_ms = fade_ms);
                        store("fade", body(&Fade { fade_ms }));
                    }
                    None => note.set("Prelínanie je 0 až 10 sekúnd.".to_string()),
                }
                retype(&ev, &fade_shown.get_untracked());
            };
            // #392 gap 2: the item's own transition (a Memo, as the fade).
            let xfade_shown = Memo::new(move |_| item_transition_shown(asked_x.get()));
            let on_xfade = move |ev: leptos::ev::Event| {
                match item_transition_typed(&event_target_value(&ev)) {
                    Ok(xfade_ms) => {
                        #[derive(Serialize)]
                        struct Transition {
                            xfade_ms: Option<u64>,
                        }
                        asked_x.set(xfade_ms);
                        store_x("transition", body(&Transition { xfade_ms }));
                    }
                    Err(why) => note.set(why.to_string()),
                }
                retype(&ev, &xfade_shown.get_untracked());
            };
            // #392 gap 3: sent only when the choice differs from the one in
            // force (a select re-dispatching the same value saves nothing).
            let on_fit = move |ev: leptos::ev::Event| {
                let Some(place) = place_of_name(&event_target_value(&ev)) else {
                    return;
                };
                if place == asked.get_untracked().place {
                    return;
                }
                #[derive(Serialize)]
                struct Fit {
                    fit: &'static str,
                }
                asked.update(|part| part.place = place);
                store_fit("fit", body(&Fit { fit: place_name(place) }));
                // after the save's own clear; a failure writes over it
                note.set(PLACE_NEXT_PLAY_SK.to_string());
            };
            let fit = (!sound).then(|| {
                view! {
                    <label class="pres-trim-point" title=PLACE_TOOLTIP_SK>
                        <span class="pres-trim-label">{PLACE_LABEL_SK}</span>
                        <select
                            class="pres-input pres-trim-fit"
                            data-testid="presentation-trim-fit"
                            prop:value=move || place_name(placed.get())
                            on:change=on_fit
                        >
                            {ITEM_PLACES
                                .into_iter()
                                .map(|place| {
                                    view! {
                                        <option
                                            value=place_name(place)
                                            selected=move || placed.get() == place
                                        >
                                            {place_label_sk(place)}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    </label>
                }
            });
            let transition = view! {
                <label class="pres-trim-point">
                    <span class="pres-trim-label">{ITEM_TRANSITION_LABEL_SK}</span>
                    <input
                        class="pres-input pres-trim-time"
                        type="text"
                        inputmode="decimal"
                        autocomplete="off"
                        title=ITEM_TRANSITION_TOOLTIP_SK
                        data-testid="presentation-trim-xfade"
                        placeholder=move || placeholder.get()
                        prop:value=move || xfade_shown.get()
                        on:change=on_xfade
                    />
                    <span class="pres-trim-unit">"s"</span>
                </label>
            };
            if length_ms == 0 {
                // A photo: its placement and its transition.
                return view! {
                    <div class="pres-trim" data-testid="presentation-trim" data-item=id.to_string()>
                        <div class="pres-trim-head">
                            <span class="pres-trim-title">"Prechod a prispôsobenie: " {title}</span>
                            <span class="pres-trim-note" data-testid="presentation-trim-note">
                                {move || note.get()}
                            </span>
                        </div>
                        {fit}
                        {transition}
                    </div>
                }
                .into_any();
            }
            // The file's length as the server checks it: the bar may run a
            // part of a second past it.
            let here = Signal::derive(move || here.get().map(|ms| ms.min(length_ms)));
            view! {
                <div class="pres-trim" data-testid="presentation-trim" data-item=id.to_string()>
                    <div class="pres-trim-head">
                        <span class="pres-trim-title">"Strih: " {title}</span>
                        <span class="pres-trim-sum" data-testid="presentation-trim-sum">
                            {move || {
                                tile_points(points(), length_ms)
                                    .unwrap_or_else(|| {
                                        format!("hrá celé ({})", format_position(length_ms))
                                    })
                            }}
                        </span>
                        <span class="pres-trim-note" data-testid="presentation-trim-note">
                            {move || note.get()}
                        </span>
                    </div>
                    <Point
                        label="Začiatok"
                        here_label="Začiatok tu"
                        testid="presentation-trim-start"
                        none="0:00"
                        value=Signal::derive(move || points().start_ms)
                        here=here
                        note=note
                        set=Callback::new(move |start_ms| {
                            set.run(Trim { start_ms, ..asked.get_untracked().trim })
                        })
                    />
                    <Point
                        label="Koniec"
                        here_label="Koniec tu"
                        testid="presentation-trim-end"
                        none=format_position(length_ms)
                        value=Signal::derive(move || points().end_ms)
                        here=here
                        note=note
                        set=Callback::new(move |end_ms| {
                            set.run(Trim { end_ms, ..asked.get_untracked().trim })
                        })
                    />
                    <label class="pres-trim-point">
                        <span class="pres-trim-label">"Prelínanie"</span>
                        <input
                            class="pres-input pres-trim-time"
                            type="text"
                            inputmode="decimal"
                            autocomplete="off"
                            title="Koľko sekúnd sa obraz a zvuk rozbieha na začiatku a doznieva na konci (0 = vôbec)"
                            data-testid="presentation-trim-fade"
                            prop:value=move || fade_shown.get()
                            on:change=on_fade
                        />
                        <span class="pres-trim-unit">"s na začiatku aj na konci"</span>
                    </label>
                    {(!sound).then(|| view! {
                        <label class="pres-trim-point pres-trim-hold" title=END_HOLD_TOOLTIP_SK>
                            <input
                                type="checkbox"
                                data-testid="presentation-trim-hold"
                                prop:checked=move || held.get()
                                on:change=move |ev| {
                                    #[derive(Serialize)]
                                    struct End {
                                        hold: bool,
                                    }
                                    let hold = event_target_checked(&ev);
                                    asked.update(|part| part.hold_end = hold);
                                    store_end("end", body(&End { hold }));
                                }
                            />
                            <span class="pres-trim-label">{END_HOLD_LABEL_SK}</span>
                        </label>
                    })}
                    {fit}
                    {transition}
                </div>
            }
            .into_any()
        })
    }
}

/// A body of plain numbers always serialises.
fn body(value: &impl Serialize) -> serde_json::Value {
    serde_json::to_value(value).unwrap_or_default()
}

/// Put `text` into the field `ev` came from: the value as it is kept ("75"
/// reads 1:15), or the old one after a refusal.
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
    note: RwSignal<String>,
    set: Callback<Option<u64>>,
) -> impl IntoView {
    // A Memo: a change of the other point never touches this field.
    let shown = Memo::new(move |_| value.get().map(format_point).unwrap_or_default());
    let on_change = move |ev: leptos::ev::Event| {
        let text = event_target_value(&ev);
        let typed = match text.trim() {
            "" => Some(None),
            text => parse_point(text).map(Some),
        };
        match typed {
            Some(point) => set.run(point),
            None => note.set(NO_TIME.to_string()),
        }
        retype(&ev, &shown.get_untracked());
    };
    view! {
        <div class="pres-trim-point">
            <label class="pres-trim-typed">
                <span class="pres-trim-label">{label}</span>
                <input
                    class="pres-input pres-trim-time"
                    type="text"
                    autocomplete="off"
                    placeholder=none
                    data-testid=testid
                    prop:value=move || shown.get()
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
                on:click=move |_| set.run(None)
            >
                "✕"
            </button>
        </div>
    }
}
