//! #378: the presentation's slideshow row, "Automaticky prepínať · čas na
//! fotku · prelínanie · dookola" (owner's ROZHODNUTÉ 11.12.2026: 5 s a photo,
//! a 1 s fade, round and round).
//!
//! Every change is saved at once (`PUT /api/v1/presentations/{id}/slideshow`,
//! the whole settings) and applies from the next item; nothing to press. The
//! rules and the texts are `sp_core::presentation_slideshow`, the server's
//! own. A typed time that is refused stays in its field with the reason
//! beside it until it is corrected.
//!
//! The saves go out one at a time, the newest waiting one next (two quick
//! changes never land old after new), and for 5 s after a save the page's
//! read may not put back a value it read before the save landed.

use leptos::prelude::*;
use sp_core::presentation_slideshow::{Edit, Slideshow};
use sp_core::presentation_trim::format_seconds;

use crate::api;
use crate::components::player::now_ms;

/// How long after a save a read that differs is taken for one made before it.
const SAVE_QUIET_MS: u64 = 5_000;
/// How long one save may take before it is given up (a server that never
/// answers must not hold the queue).
const SAVE_WAITS_MS: u32 = 10_000;

/// `stored` = the presentation's settings as the page last read them (every
/// 2 s).
#[component]
pub fn PresentationSlideshow(presentation: i64, stored: Memo<Option<Slideshow>>) -> impl IntoView {
    // As last asked; the stored value takes over when it changes, unless a
    // save of ours is under way or just landed.
    let asked = RwSignal::new(untrack(move || stored.get().unwrap_or_default()));
    // (a save in flight, the newest one waiting, quiet until).
    let sends = StoredValue::new((false, None::<Slideshow>, 0_u64));
    Effect::new(move |_| {
        let Some(show) = stored.get() else {
            return;
        };
        let quiet =
            sends.with_value(|(busy, next, until)| *busy || next.is_some() || now_ms() < *until);
        if !quiet {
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
    // One save in flight; a newer change waits and replaces an older waiting
    // one. Every read in the task is a `try_*`: it may outlive the page.
    let send = move |show: Slideshow| {
        let start = sends.try_update_value(|(busy, next, until)| {
            *until = now_ms().saturating_add(SAVE_QUIET_MS);
            if *busy {
                *next = Some(show);
                false
            } else {
                *busy = true;
                true
            }
        });
        if start != Some(true) {
            return;
        }
        leptos::task::spawn_local(async move {
            let path = format!("/api/v1/presentations/{presentation}/slideshow");
            let mut show = show;
            loop {
                if let Err(e) = api::put_json_empty_within(&path, &show, SAVE_WAITS_MS).await {
                    let _ = note.try_set(format!("Neuložené: {e}"));
                }
                let next = sends.try_update_value(|(busy, next, until)| {
                    *until = now_ms().saturating_add(SAVE_QUIET_MS);
                    let taken = next.take();
                    *busy = taken.is_some();
                    taken
                });
                match next.flatten() {
                    Some(newer) => show = newer,
                    None => break,
                }
            }
            // Once the quiet window is over, the stored value wins again
            // (another device's change, a save that failed), even when the
            // page's read did not change meanwhile.
            gloo_timers::future::TimeoutFuture::new(SAVE_QUIET_MS as u32 + 100).await;
            let quiet = sends
                .try_with_value(|(busy, next, until)| *busy || next.is_some() || now_ms() < *until);
            if quiet == Some(false)
                && let Some(Some(show)) = stored.try_get_untracked()
            {
                let _ = asked.try_set(show);
            }
        });
    };
    let change = move |edit: Edit<'_>| match asked.get_untracked().edited(edit) {
        Ok(show) => {
            note.set(String::new());
            asked.set(show);
            send(show);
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
            <label class="pres-show-time" title=sp_core::presentation_slideshow::FADE_TOOLTIP_SK>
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
