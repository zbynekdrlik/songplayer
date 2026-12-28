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
    /// #265: `/blok`, the phone page to block a song on this node. #248:
    /// a tab of the phone's bottom bar only.
    Block,
    /// #248: `/stav`, the health bar's every text and the audio panel.
    Status,
    /// #360: `/zdielat`, share this computer's screen (no tab: the Program
    /// page links here).
    Share,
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
            Self::Status => "/stav",
            Self::Share => "/zdielat",
        }
    }

    /// #248: the title the top bar shows for this page.
    pub fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "Program",
            Self::Live => "Naživo",
            Self::Lyrics => "Texty",
            Self::Dabing => "Dabing",
            Self::Presentations => "Prezentácie",
            Self::Settings => "Nastavenia",
            Self::Block => "Blokovať skladbu",
            Self::Status => "Stav systému",
            Self::Share => "Zdieľanie",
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
            "/stav" => Self::Status,
            "/zdielat" => Self::Share,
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

/// Open a page in the app: the address bar follows, so a reload lands on it.
/// Never a page load, which would mount the program bar anew (#379).
pub fn open_page(page: RwSignal<Page>, target: Page) {
    page.set(target);
    push_path(target.as_path());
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

    let go = move |target: Page| open_page(page, target);
    // The browser's Back and Forward move between the pages opened so.
    window_event_listener(leptos::ev::popstate, move |_| {
        let target = Page::from_path(&current_path());
        if page.get_untracked() != target {
            page.set(target);
        }
    });

    // #379: the program, polled once for the whole app.
    let program = crate::components::program::Program::install();
    // #377: the files sent to presentations, for the whole app (a page
    // change never stops or hides them).
    crate::components::uploads::Uploads::install();

    // Start WebSocket connection.
    crate::ws::connect(store);

    // #194 r3: the playlists are loaded at the app level, so every page
    // (Lyrics, Live, Dabing) has `store.playlists` on a cold deep link too.
    // #379: and again when a page is opened, or when a source nobody listed
    // comes on program: the program bar offers a presentation made in another
    // browser as well.
    Effect::new(move |_| {
        page.track();
        leptos::task::spawn_local(store.load_playlists());
    });
    Effect::new(move |_| {
        let unlisted = program.source.get().is_some_and(|id| {
            store
                .playlists
                .with_untracked(|all| !all.is_empty() && id > 0 && all.iter().all(|p| p.id != id))
        });
        if unlisted {
            leptos::task::spawn_local(store.load_playlists());
        }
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

    // #248: the phone's "Viac" sheet (the rail's other pages).
    let more = RwSignal::new(false);
    let item = move |target: Page,
                     testid: &'static str,
                     icon: &'static str,
                     label: &'static str,
                     class: &'static str| {
        view! {
            <button
                class=format!("nav-item {class}")
                class:active=move || page.get() == target
                data-testid=testid
                title=target.title()
                on:click=move |_| {
                    more.set(false);
                    go(target);
                }
            >
                <span class="nav-icon" aria-hidden="true">{icon}</span>
                <span class="nav-label">{label}</span>
            </button>
        }
    };

    view! {
        <div class="app-shell">
            // #248 mockup v2: ONE nav — a rail of icons on a wide screen, a
            // bottom tab bar (Program, Naživo, Prezent., Blok, Viac) on a phone,
            // where "Viac" opens the rail's other pages as a sheet. Same
            // buttons and testids at every width.
            <nav class="navbar" class:nav-more-open=move || more.get() data-testid="navbar">
                <span class="logo" aria-hidden="true">"SP"</span>
                {item(Page::Dashboard, "nav-dashboard", "◉", "Program", "")}
                {item(Page::Live, "nav-live", "☰", "Naživo", "")}
                {item(Page::Presentations, "nav-presentations", "▦", "Prezent.", "")}
                {item(Page::Lyrics, "nav-lyrics", "¶", "Texty", "nav-more-item")}
                {item(Page::Dabing, "nav-dabing", "🎙", "Dabing", "nav-more-item")}
                {item(Page::Block, "nav-block", "⊘", "Blok", "nav-phone-only")}
                <span class="nav-spacer"></span>
                {item(Page::Status, "nav-status", "♥", "Stav", "nav-more-item")}
                {item(Page::Settings, "nav-settings", "⚙", "Nastav.", "nav-more-item")}
                <button
                    class="nav-item nav-phone-only"
                    class:active=move || more.get()
                    data-testid="nav-more"
                    aria-expanded=move || more.get().to_string()
                    on:click=move |_| more.update(|m| *m = !*m)
                >
                    <span class="nav-icon" aria-hidden="true">"⋯"</span>
                    <span class="nav-label">"Viac"</span>
                </button>
            </nav>
            <div class="app-main">
                // #379: on every page, mounted once. FIRST: the top bar under
                // it changes its height, and nothing may move a cut button.
                <crate::components::program_control::ProgramControl />
                <header class="topbar" data-testid="topbar">
                    <span class="brand">"MediaPlayer"</span>
                    <span class="page-title" data-testid="page-title">{move || page.get().title()}</span>
                    // #377: a running upload, on every page.
                    <crate::components::uploads::UploadIndicator />
                    // #194 r3b: ONE status strip on EVERY page; #248: compact
                    // here (a fine item = its dot + short name), every text on
                    // the Stav page, which mounts it instead (one instance:
                    // one set of testids).
                    {move || (page.get() != Page::Status).then(|| view! {
                        <crate::components::health_bar::HealthBar compact=true on_open=Callback::new(move |_| go(Page::Status)) />
                    })}
                </header>
                <main class="content">
                    {move || match page.get() {
                        Page::Dashboard => pages::dashboard::DashboardPage().into_any(),
                        Page::Live => pages::live::LivePage().into_any(),
                        Page::Settings => pages::settings::SettingsPage().into_any(),
                        Page::Lyrics => pages::lyrics::LyricsPage().into_any(),
                        Page::Dabing => pages::dabing::DabingPage().into_any(),
                        Page::Presentations => pages::presentations::PresentationsPage().into_any(),
                        Page::Block => pages::block::BlockPage().into_any(),
                        Page::Share => pages::share::SharePage().into_any(),
                        Page::Status => view! {
                            <section class="status-page" data-testid="status-page">
                                <crate::components::health_bar::HealthBar compact=false />
                            </section>
                        }.into_any(),
                    }}
                </main>
            </div>
        </div>
    }
}
