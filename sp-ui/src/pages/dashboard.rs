//! Main dashboard page. #165: a playlist SELECTOR + ONE work area (the playing
//! playlist preselected) instead of a grid of every playlist card.

use leptos::prelude::*;

use crate::app::{Page, open_page};
use crate::components::{download_queue, playlist_picker, playlist_workspace, selection};
use crate::store::DashboardStore;

#[component]
pub fn DashboardPage() -> impl IntoView {
    let store = use_context::<DashboardStore>().expect("DashboardStore in context");
    let page = expect_context::<RwSignal<Page>>();

    // #194 r3: playlists are loaded once at the app level (`App`), so every
    // page — not only the Dashboard — has `store.playlists`. The Dashboard no
    // longer fetches them itself.

    // #165: auto-follow the playlist on program. Runs until the selection is
    // pinned (a user click / `<select>`) AND still valid. #266: a page load
    // (a reload too) is never pinned — `App` seeds the persisted pick
    // unpinned — so the work area opens on the playlist ON PROGRAM, not on
    // the last clicked card (the owner at PP found ytfast paused in the work
    // area while ytslow was on the wall); with nothing on program it keeps
    // what it shows (that persisted pick, or the last playlist it followed),
    // else the first by name (`selection::choose_default`). Reads of
    // `selected_playlist` are UNTRACKED so the Effect never re-triggers on
    // its own write.
    let _auto = Effect::new(move |_| {
        let pls = store.playlists.get();
        let np = store.now_playing.get();
        let pinned = store.selection_pinned.get();
        if pls.is_empty() {
            return;
        }
        let sel = store.selected_playlist.get_untracked();
        let valid = sel.is_some_and(|id| pls.iter().any(|p| p.id == id));
        if pinned && valid {
            return;
        }
        // #225 review rounds 2-4: keep a valid selection until the replay has
        // told EVERY playlist's state (`selection::states_known`): a partial
        // replay never flips the work area to the first by name.
        if valid && !selection::states_known(&pls, &np) {
            return;
        }
        if let Some(target) = selection::choose_default(&pls, &np, sel.filter(|_| valid))
            && sel != Some(target)
        {
            store.selected_playlist.set(Some(target));
        }
    });

    view! {
        <div class="dashboard">
            // #248: the page's title is the top bar's ("Program").
            // #379: the program bar is the shell's (`App`), on every page.
            // #360: where this computer shares. No cut, so not in the bar.
            <a
                class="program-share-link"
                data-testid="program-share-link"
                href="/zdielat"
                on:click=move |ev| {
                    // A new tab or window (Ctrl / Shift / ⌘) stays the browser's.
                    if !(ev.ctrl_key() || ev.shift_key() || ev.meta_key()) {
                        ev.prevent_default();
                        open_page(page, Page::Share);
                    }
                }
            >
                "Zdieľať obrazovku z tohto počítača…"
            </a>

            <div class="error-banner">
                {move || {
                    let errs = store.errors.get();
                    if errs.is_empty() {
                        view! { <span></span> }.into_any()
                    } else {
                        let last = errs.last().cloned().unwrap_or_default();
                        view! {
                            <crate::components::state_block::StateBlock kind=crate::components::state_block::StateKind::Error(last) />
                        }
                        .into_any()
                    }
                }}
            </div>

            <div class="dashboard-body" data-testid="ov-grid">
                <playlist_picker::PlaylistPicker />
                <playlist_workspace::PlaylistWorkspace />
            </div>

            <download_queue::DownloadQueue />
        </div>
    }
}
