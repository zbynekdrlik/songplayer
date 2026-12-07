//! Root App component with tab-based navigation.

use leptos::prelude::*;

use crate::pages;
use crate::store::DashboardStore;

/// Which page is currently active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Dashboard,
    Live,
    Settings,
    Lyrics,
    Dabing,
    /// #362: `/prezentacie`, prepare a presentation and play it by a click.
    Presentations,
    /// #265: `/blok`, the phone page to block a song on this node. No tab:
    /// it is reached by its short address.
    Block,
}

impl Default for Page {
    fn default() -> Self {
        Self::Dashboard
    }
}

impl Page {
    /// Path segment used in the browser URL. Kept short so the address bar
    /// stays readable and so reload restores the right tab.
    pub fn as_path(self) -> &'static str {
        match self {
            Self::Dashboard => "/",
            Self::Live => "/live",
            Self::Lyrics => "/lyrics",
            Self::Dabing => "/dabing",
            Self::Presentations => "/prezentacie",
            Self::Settings => "/settings",
            Self::Block => "/blok",
        }
    }

    /// Parse the path segment of the current URL back to a `Page`. Unknown
    /// paths fall back to the default (`Dashboard`) so an old bookmark or a
    /// shared link can never wedge the UI.
    pub fn from_path(path: &str) -> Self {
        match path {
            "/live" => Self::Live,
            "/lyrics" => Self::Lyrics,
            "/dabing" => Self::Dabing,
            "/prezentacie" => Self::Presentations,
            "/settings" => Self::Settings,
            "/blok" => Self::Block,
            _ => Self::Dashboard,
        }
    }
}

/// Read the current browser pathname. Returns `"/"` outside the browser
/// (e.g. during unit tests), so the result is always a valid path.
fn current_path() -> String {
    web_sys::window()
        .and_then(|w| w.location().pathname().ok())
        .unwrap_or_else(|| "/".to_string())
}

/// Update the browser address bar without triggering a reload. Best-effort —
/// a missing `history` API just no-ops, which is acceptable degradation.
fn push_path(path: &str) {
    if let Some(win) = web_sys::window()
        && let Ok(history) = win.history()
    {
        let _ = history.push_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(path));
    }
}

#[component]
pub fn App() -> impl IntoView {
    let store = DashboardStore::new();
    provide_context(store);

    // #165: seed the work-area selection from a persisted value (URL
    // `?playlist=<id>` first, else localStorage) exactly once at startup.
    // #266: the seed is UNPINNED — a page load (a reload too) shows the
    // playlist on program once the replay told every state (the dashboard's
    // auto-follow); the persisted pick is shown only until then, and kept
    // when nothing is on program. Only the operator's click
    // (`selection::select`) pins, for the session. No persisted value →
    // selection stays None until the auto-follow picks.
    if let Some(id) = crate::components::selection::persisted_selection() {
        store.selected_playlist.set(Some(id));
    }

    // Restore the active tab from the current URL so reloads keep the user
    // on the page they were on (previously everything snapped back to
    // Dashboard because page state was an ephemeral RwSignal).
    let initial = Page::from_path(&current_path());
    let page = RwSignal::new(initial);
    provide_context(page);

    // #256: record how the dashboard is used (never in an automated session).
    crate::usage::install(page);

    // When the user clicks a tab, also update the address bar so a
    // subsequent reload lands on the same page.
    let go = move |target: Page| {
        page.set(target);
        push_path(target.as_path());
    };

    // Start WebSocket connection.
    crate::ws::connect(store);

    // #194 r3: load the playlist list ONCE at the app level so every page
    // (Lyrics, Live, Dabing) has `store.playlists` — previously only the
    // Dashboard fetched it, so a cold `/lyrics` / `/live` deep link showed no
    // playlist sections at all. One shared load, no per-page duplication.
    Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            if let Ok(playlists) =
                crate::api::get::<Vec<sp_core::models::Playlist>>("/api/v1/playlists").await
            {
                store.playlists.set(playlists);
            }
        });
    });

    // #184: poll the Dabing list at the app level too, so `store.dabing` (and the
    // Dabing playlist id) exist on EVERY page — the shared Player's mixer slot
    // must pick the dub mixer for a playing dub video on the Dashboard / Live,
    // not only after visiting /dabing (defect B). Same `poll_value` helper + 2 s
    // cadence the Dabing page used; the cancel flag never fires (the app root
    // never unmounts), and every store write is `try_set` (disposal-safe).
    let dabing_cancel = RwSignal::new(false);
    Effect::new(move |_| {
        crate::store::poll_value("/api/v1/dabing", 2_000, dabing_cancel, move |v| {
            if let Some(pid) = v.get("playlist_id").and_then(|p| p.as_i64())
                && store.dabing_playlist_id.try_get_untracked().flatten() != Some(pid)
            {
                let _ = store.dabing_playlist_id.try_set(Some(pid));
            }
            let rows = v
                .get("videos")
                .and_then(|a| serde_json::from_value::<Vec<crate::store::DubRow>>(a.clone()).ok())
                .unwrap_or_default();
            store.dabing.try_set(rows).is_some()
        });
    });

    view! {
        <nav class="navbar">
            <span class="logo">"SongPlayer"</span>
            <button
                class:active=move || page.get() == Page::Dashboard
                data-testid="nav-dashboard"
                on:click=move |_| go(Page::Dashboard)
            >
                "Prehľad"
            </button>
            <button
                class:active=move || page.get() == Page::Live
                data-testid="nav-live"
                on:click=move |_| go(Page::Live)
            >
                "Naživo"
            </button>
            <button
                class:active=move || page.get() == Page::Lyrics
                data-testid="nav-lyrics"
                on:click=move |_| go(Page::Lyrics)
            >
                "Texty"
            </button>
            <button
                class:active=move || page.get() == Page::Dabing
                data-testid="nav-dabing"
                on:click=move |_| go(Page::Dabing)
            >
                "Dabing"
            </button>
            <button
                class:active=move || page.get() == Page::Presentations
                data-testid="nav-presentations"
                on:click=move |_| go(Page::Presentations)
            >
                "Prezentácie"
            </button>
            <button
                class:active=move || page.get() == Page::Settings
                data-testid="nav-settings"
                on:click=move |_| go(Page::Settings)
            >
                "Nastavenia"
            </button>
        </nav>
        // #194 r3b: ONE status strip on EVERY page (WS, OBS, genlock, Resolume,
        // tools, LAN, version). Mounted once here above the page switch so the
        // same strip + same testids render everywhere. It carries the WS badge
        // and the `version` testid (post-deploy + version-assertion contract)
        // that used to live in the navbar.
        <crate::components::health_bar::HealthBar />
        <main class="content">
            {move || match page.get() {
                Page::Dashboard => pages::dashboard::DashboardPage().into_any(),
                Page::Live => pages::live::LivePage().into_any(),
                Page::Settings => pages::settings::SettingsPage().into_any(),
                Page::Lyrics => pages::lyrics::LyricsPage().into_any(),
                Page::Dabing => pages::dabing::DabingPage().into_any(),
                Page::Presentations => pages::presentations::PresentationsPage().into_any(),
                Page::Block => pages::block::BlockPage().into_any(),
            }}
        </main>
    }
}
