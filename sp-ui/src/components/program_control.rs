//! #209 / #379: the program bar — what is on program, and one button per
//! source that cuts to it on ONE click (`POST /api/v1/program/cut`,
//! frame-accurate on the boundary after next, server-side).
//!
//! #379 (the owner, 10.12.2026): it is on every page. `App` mounts it ONCE,
//! as the first thing above the top bar, sticky at the top: nothing above it
//! can move it, and a page change never remounts it. The amber border and
//! "Klik hneď prepína program" say what a click does, so only cuts are
//! inside. Its height is bounded (style.css, "The program bar"): the sources
//! wrap, or on a phone (a touch screen) are one row swiped sideways, and
//! Blank has its own place, always in reach.
//!
//! The state, the cut and the button are `program.rs`'s.
//!
//! The sources: the playlists and the presentations by name; #360 the
//! screen share while a sharer is connected; #245 Blank, always, last.
//!
//! #215: the "Prechod" line shows the transition every cut uses (a crossfade
//! of N ms or a hard cut, from Nastavenia or the default) and a running
//! fade's progress; a phone leaves it out.
//!
//! #450: beside each playlist's and presentation's cut stands its sound icon
//! (`program.rs` `SoundButton`, testid `program-sound`): only its sound goes
//! on program. While a sound is held, `program-source` names both.
//!
//! #221: a playlist the server refuses (inactive, or no scene in its catalog)
//! is disabled with the reason; a cut refused before that was known shows
//! "Strih odmietnutý: <why>" under the bar, over the page, which never moves.
//!
//! Testids (set here, never by a caller): `program-control`, `program-source`
//! (the on-program name), `program-warning`, `program-transition`,
//! `program-scroll` (the sources but Blank), `program-group-{music,
//! presentations,other}`, `program-cut` (one per source, `data-playlist-id`
//! `-2` Blank, `-3` the share), `program-error`.

use leptos::html::Div;
use leptos::prelude::*;
use sp_core::config::{
    PROGRAM_BLANK_ID, PROGRAM_BLANK_LABEL, PROGRAM_SHARE_ID, PROGRAM_SHARE_LABEL,
};
use sp_core::shell;
use wasm_bindgen::JsCast;

use crate::app::Page;
use crate::components::program::{CutButton, Program, ProgramState, SoundButton, source_name};
use crate::store::DashboardStore;

/// Scroll `row` (only it, never the page) so that the button of the source on
/// program, if it has one, stands in its middle.
fn show_on_program(row: &web_sys::HtmlElement) {
    let Some(on) = row
        .query_selector(".cut-on")
        .ok()
        .flatten()
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
    else {
        return;
    };
    row.set_scroll_left(on.offset_left() - (row.client_width() - on.offset_width()) / 2);
    row.set_scroll_top(on.offset_top() - (row.client_height() - on.offset_height()) / 2);
}

#[component]
pub fn ProgramControl() -> impl IntoView {
    let store = expect_context::<DashboardStore>();
    let program = expect_context::<Program>();
    let page = expect_context::<RwSignal<Page>>();

    // Memos, so an unchanged poll never touches the bar.
    let told = move |read: fn(&ProgramState) -> bool| {
        Memo::new(move |_| program.state.with(|s| s.as_ref().is_some_and(read)))
    };
    let known = told(|_| true);
    let on_air = told(|s| s.source.is_some());
    let share_on = told(|s| s.share.connected);
    let share_title = Memo::new(move |_| {
        let who = program
            .state
            .with(|s| s.as_ref().and_then(|s| s.share.sharer.clone()));
        let who = who.unwrap_or_default();
        format!("Strih na program — obrazovka zdieľaná z počítača {who}")
    });
    let transition = Memo::new(move |_| {
        program
            .state
            .with(|s| s.as_ref().map(|s| s.transition.label()))
            .unwrap_or_default()
    });
    let name = Memo::new(move |_| {
        if !known.get() {
            return "…".to_string();
        }
        let held = program
            .state
            .with(|s| s.as_ref().and_then(ProgramState::held_sound));
        store.playlists.with(|all| {
            let picture = source_name(program.source.get(), all);
            match held {
                Some(_) => format!("{picture} + zvuk {}", source_name(held, all)),
                None => picture,
            }
        })
    });
    let presentations = Memo::new(move |_| {
        store
            .playlists
            .with(|all| all.iter().any(|p| p.kind == shell::PRESENTATION_KIND))
    });

    // The sources open with the one on program in view: once the app knows
    // it, and when the operator opens another page. Never on a cut, never
    // when a lost connection comes back, and never under a finger: a row that
    // moves by itself puts another cut under it.
    let row = NodeRef::<Div>::new();
    let touched = StoredValue::new(false);
    let listed = Memo::new(move |_| store.playlists.with(|all| !all.is_empty()));
    Effect::new(move |shown: Option<Option<Page>>| {
        let (open, shown) = (page.get(), shown.flatten());
        if !(known.get() && listed.get()) || shown == Some(open) {
            return shown;
        }
        // After the buttons this same change draws.
        request_animation_frame(move || {
            if !touched.get_value()
                && let Some(row) = row.get_untracked()
            {
                show_on_program(&row);
            }
        });
        Some(open)
    });

    // #248 mockup v2: the cuts grouped Hudba / Prezentácie / Ostatné.
    let cuts = move |pick: fn(shell::CutGroups) -> Vec<sp_core::models::Playlist>| {
        view! {
            <For
                each=move || pick(shell::cut_groups(&store.playlists.get()))
                key=|p| (p.id, p.name.clone())
                children=move |p| {
                    let name = p.name.clone();
                    view! {
                    <span class="program-pair">
                        <CutButton source=p.id testid="program-cut" class="program-cut">{p.name}</CutButton>
                        <SoundButton source=p.id name />
                    </span>
                }}
            />
        }
    };

    view! {
        <section class="program-control" data-testid="program-control" aria-label="Program">
            <div class="program-now">
                <div class="program-line">
                    <span class="program-title" class:program-title-on=move || on_air.get()>"● Na programe"</span>
                    <span class="program-source" data-testid="program-source" title=move || name.get()>
                        {move || name.get()}
                    </span>
                </div>
                <span class="program-warning" data-testid="program-warning">"⚠ Klik hneď prepína program"</span>
                <span class="program-transition" data-testid="program-transition" title=move || transition.get()>
                    {move || transition.get()}
                </span>
            </div>
            <div
                class="program-scroll"
                data-testid="program-scroll"
                node_ref=row
                on:touchstart=move |_| touched.set_value(true)
                on:touchend=move |_| touched.set_value(false)
                on:touchcancel=move |_| touched.set_value(false)
            >
                <div class="program-group" data-testid="program-group-music">
                    <span class="program-group-label">"Hudba"</span>
                    {cuts(|g: shell::CutGroups| g.music)}
                </div>
                <Show when=move || presentations.get()>
                    <div class="program-group" data-testid="program-group-presentations">
                        <span class="program-group-label">"Prezentácie"</span>
                        {cuts(|g: shell::CutGroups| g.presentations)}
                    </div>
                </Show>
                <Show when=move || share_on.get()>
                    <div class="program-group" data-testid="program-group-other">
                        <span class="program-group-label">"Ostatné"</span>
                        <CutButton source=PROGRAM_SHARE_ID testid="program-cut" class="program-cut" title=share_title>
                            {PROGRAM_SHARE_LABEL}
                        </CutButton>
                    </div>
                </Show>
            </div>
            <CutButton source=PROGRAM_BLANK_ID testid="program-cut" class="program-cut program-cut-blank"
                title="Strih na program — čierna, bez zvuku">
                {PROGRAM_BLANK_LABEL}
            </CutButton>
            <div class="program-error" data-testid="program-error" role="alert">
                {move || program.error.get().unwrap_or_default()}
            </div>
        </section>
    }
}
