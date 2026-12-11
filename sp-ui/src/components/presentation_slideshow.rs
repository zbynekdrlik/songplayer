//! #378: the presentation's slideshow row, "Automaticky prepínať · čas na
//! fotku · prelínanie · dookola" (owner's ROZHODNUTÉ 11.12.2026: 5 s a photo,
//! a 1 s fade, round and round).
//!
//! Every change is saved at once (`PUT /api/v1/presentations/{id}/slideshow`,
//! the whole settings) and applies from the next item; nothing to press. The
//! rules and the texts are `sp_core::presentation_slideshow`, the server's
//! own. A typed time that is refused stays in its field with the reason
//! beside it until it is corrected.

use leptos::prelude::*;
use sp_core::presentation_slideshow::{Edit, Slideshow};
use sp_core::presentation_trim::format_seconds;

use crate::api;

/// `stored` = the presentation's settings as last read; `saved` = read the
/// presentation again after a save.
#[component]
pub fn PresentationSlideshow(
    presentation: i64,
    stored: Memo<Option<Slideshow>>,
    saved: Callback<()>,
) -> impl IntoView {
    // As last asked; the stored value takes over when it changes.
    let asked = RwSignal::new(untrack(move || stored.get().unwrap_or_default()));
    Effect::new(move |_| {
        if let Some(show) = stored.get() {
            asked.set(show);
        }
    });
    // One Memo a field: a save of one field, or the page's read, re-sets
    // only a field whose value changed, never the one being typed into.
    let on = Memo::new(move |_| asked.get().on);
    let slide = Memo::new(move |_| asked.get().slide_ms);
    let fade = Memo::new(move |_| asked.get().fade_ms);
    let looped = Memo::new(move |_| asked.get().looped);
    let note = RwSignal::new(String::new());
    let change = move |edit: Edit<'_>| match asked.get_untracked().edited(edit) {
        Ok(show) => {
            note.set(String::new());
            asked.set(show);
            leptos::task::spawn_local(async move {
                let path = format!("/api/v1/presentations/{presentation}/slideshow");
                match api::put_json_empty(&path, &show).await {
                    Ok(()) => saved.run(()),
                    Err(e) => {
                        let _ = note.try_set(format!("Neuložené: {e}"));
                    }
                }
            });
            true
        }
        Err(why) => {
            note.set(why.to_string());
            false
        }
    };
    // A refused time keeps what was typed; an accepted one shows as stored.
    let typed = move |ev: leptos::ev::Event, slide: bool| {
        let text = event_target_value(&ev);
        let edit = if slide {
            Edit::Slide(&text)
        } else {
            Edit::Fade(&text)
        };
        if change(edit) {
            let show = asked.get_untracked();
            let ms = if slide { show.slide_ms } else { show.fade_ms };
            if let Some(input) = ev
                .target()
                .and_then(|t| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlInputElement>(t).ok())
            {
                input.set_value(&format_seconds(ms));
            }
        }
    };
    view! {
        <div class="pres-show" data-testid="presentation-slideshow"
            data-on=move || on.get().to_string()>
            <label class="pres-show-check">
                <input
                    type="checkbox"
                    data-testid="presentation-slideshow-on"
                    prop:checked=move || on.get()
                    on:change=move |ev| { change(Edit::On(event_target_checked(&ev))); }
                />
                "Automaticky prepínať"
            </label>
            <label class="pres-show-time">
                "čas na fotku"
                <input
                    class="pres-input pres-show-s"
                    inputmode="decimal"
                    data-testid="presentation-slideshow-slide"
                    prop:value=move || format_seconds(slide.get())
                    on:change=move |ev| typed(ev, true)
                />
                "s"
            </label>
            <label class="pres-show-time">
                "prelínanie"
                <input
                    class="pres-input pres-show-s"
                    inputmode="decimal"
                    data-testid="presentation-slideshow-fade"
                    prop:value=move || format_seconds(fade.get())
                    on:change=move |ev| typed(ev, false)
                />
                "s"
            </label>
            <label class="pres-show-check">
                <input
                    type="checkbox"
                    data-testid="presentation-slideshow-loop"
                    prop:checked=move || looped.get()
                    on:change=move |ev| { change(Edit::Loop(event_target_checked(&ev))); }
                />
                "dookola"
            </label>
            <span class="pres-show-note" data-testid="presentation-slideshow-note">
                {move || note.get()}
            </span>
        </div>
    }
}
