//! #209 (B1 of EPIC #174): the dashboard "Program" control.
//!
//! SongPlayer is the master switcher: its own NDI output `SP-program` carries
//! whichever playlist output is cut to it. This control shows the on-program
//! source and cuts to another playlist on click (`POST /api/v1/program/cut`,
//! frame-accurate on the boundary after next, server-side). It polls
//! `GET /api/v1/program` once a second through the ONE shared `poll_into`, so a
//! cut made elsewhere (the API, Companion) shows up here too.
//!
//! #212: while the NDI input "OBS manuál" is a source (`input.enabled` with a
//! non-empty `input.source` on `GET /api/v1/program` — the server's own cut
//! rule) it is listed after the playlists, cut with `{"source": -1}`
//! (`PROGRAM_INPUT_ID`).
//!
//! #360: while a sharer is connected (`share.connected`, the server's cut
//! rule) the notebook screen share "Zdieľanie NB" is listed too, cut with
//! `{"source": -3}` (`PROGRAM_SHARE_ID`); the link `program-share-link`
//! opens `/zdielat`, where this computer shares.
//!
//! #245: "Blank", SongPlayer's own black (`PROGRAM_BLANK_ID`), is always
//! listed last, cut with `{"source": -2}`: no playlist, no cg OBS, no NDI
//! input needed.
//!
//! #215: the "Prechod" line shows the transition every cut uses (a crossfade of
//! N ms or a hard cut, and where it comes from: the Nastavenia choice, or the
//! default fade when none is chosen — #221 L5 deleted cg OBS's transition as a
//! source), and the progress of a running fade (`transition` on
//! `GET /api/v1/program`).
//!
//! #221 ROZHODNUTÉ 6022247729: every consumer takes `SP-program`, so the
//! server refuses (409) a cut to a playlist that is inactive or whose scene
//! catalog names no scene — it would black them all. `GET /api/v1/program`
//! lists those playlists (`cut_refused`, the server's own rule, polled with
//! the rest), and their buttons are DISABLED with a tooltip saying why
//! (`sp_core::program_refusal::cut_button_title`, the vocabulary the server
//! records). Before the first poll nothing is disabled; a cut the server
//! refuses then (409 + `{reason, error}`) shows "Strih odmietnutý: <why>"
//! on the error line, `<why>` = the reason code's Slovak text.
//!
//! Testids (set here, never by a caller): `program-control`, `program-source`
//! (the on-program name beside "● Na programe"), `program-transition` (the "Prechod: …" line),
//! `program-cut` (one button per source, with `data-playlist-id` (`-1` for the
//! input, `-2` for Blank) + `aria-pressed` on the on-program one, `disabled` + the reason's
//! `title` on a refused playlist), `program-error`.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use sp_core::config::{
    PROGRAM_BLANK_ID, PROGRAM_BLANK_LABEL, PROGRAM_INPUT_ID, PROGRAM_INPUT_LABEL, PROGRAM_SHARE_ID,
    PROGRAM_SHARE_LABEL,
};
use sp_core::program_refusal::{cut_button_title, refusal_text};
use sp_core::shell;

use crate::store::{DashboardStore, poll_into};

/// The part of `GET /api/v1/program` this control renders.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ProgramState {
    /// The on-program playlist id; `None` = nothing selected yet (the program
    /// carries its standby black).
    #[serde(default)]
    pub source: Option<i64>,
    /// #212: the NDI input's state.
    #[serde(default)]
    pub input: ProgramInput,
    /// #360: the screen share's state.
    #[serde(default)]
    pub share: ProgramShare,
    /// #215: the transition the next cut uses + the running window.
    #[serde(default)]
    pub transition: ProgramTransition,
    /// #221: the playlists a cut refuses now, with the reason; `None` before
    /// the first poll and when the server could not read them.
    #[serde(default)]
    pub cut_refused: Option<Vec<CutRefused>>,
}

/// One entry of `GET /api/v1/program` → `cut_refused`; also the part of a
/// refused cut's 409 body (`{reason, error}`) this control reads.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct CutRefused {
    #[serde(default)]
    pub source: i64,
    /// `sp_core::program_refusal::PLAYLIST_INACTIVE` or `NO_SCENE`.
    #[serde(default)]
    pub reason: String,
}

impl ProgramState {
    /// Why the server refuses a cut to playlist `pid` now, `None` when it
    /// does not.
    pub fn refusal(&self, pid: i64) -> Option<&str> {
        self.cut_refused
            .as_deref()?
            .iter()
            .find(|r| r.source == pid)
            .map(|r| r.reason.as_str())
    }
}

/// The part of `GET /api/v1/program` → `transition` this control renders.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ProgramTransition {
    /// `fade` or `cut`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub duration_ms: u32,
    /// `setting` or `fallback`.
    #[serde(default)]
    pub source: String,
    /// The running (or next) fade window.
    #[serde(default)]
    pub active: Option<ProgramWindow>,
}

/// A running fade window (`transition.active`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ProgramWindow {
    /// Served boundaries in percent of the window.
    #[serde(default)]
    pub progress: u32,
}

impl ProgramTransition {
    /// The "Prechod: …" line, e.g. `Prechod: prelínanie 300 ms (predvolené)`,
    /// `Prechod: strih (nastavenie)`, or with a running fade
    /// `… — prebieha 44 %`.
    pub fn label(&self) -> String {
        // Before the first poll lands there is no transition to name yet.
        if self.kind.is_empty() {
            return String::new();
        }
        let what = if self.kind == "fade" {
            format!("prelínanie {} ms", self.duration_ms)
        } else {
            "strih".to_string()
        };
        let from = match self.source.as_str() {
            "setting" => "nastavenie",
            _ => "predvolené",
        };
        match &self.active {
            Some(w) => format!("Prechod: {what} ({from}) — prebieha {} %", w.progress),
            None => format!("Prechod: {what} ({from})"),
        }
    }
}

/// The part of `GET /api/v1/program` → `input` this control renders.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ProgramInput {
    /// The input is enabled in Nastavenia.
    #[serde(default)]
    pub enabled: bool,
    /// The configured NDI source name (empty = nothing to receive).
    #[serde(default)]
    pub source: String,
}

/// The part of `GET /api/v1/program` → `share` this control renders.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ProgramShare {
    /// A sharer is connected (the server's cut rule).
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub sharer: Option<String>,
}

impl ProgramInput {
    /// A program source: enabled with a source name (the server's cut rule).
    pub fn is_source(&self) -> bool {
        self.enabled && !self.source.trim().is_empty()
    }
}

/// The on-program source's name: a playlist's name, the NDI input's,
/// Blank's or the share's label, `#<id>` for a playlist not listed, "nič"
/// for nothing selected. One rule for the Program control and `/zdielat`.
pub fn source_name(source: Option<i64>, playlists: &[sp_core::models::Playlist]) -> String {
    match source {
        Some(PROGRAM_INPUT_ID) => PROGRAM_INPUT_LABEL.to_string(),
        Some(PROGRAM_BLANK_ID) => PROGRAM_BLANK_LABEL.to_string(),
        Some(PROGRAM_SHARE_ID) => PROGRAM_SHARE_LABEL.to_string(),
        Some(id) => playlists
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| format!("#{id}")),
        None => "nič".to_string(),
    }
}

/// The ONE program cut (`POST /api/v1/program/cut`), shared by the Program
/// control and `/zdielat` (#360): the new program state, or the operator's
/// Slovak line — "Strih odmietnutý: <why>" for a 409 (the reason code in
/// Slovak), "Strih zlyhal: <error>" for anything else.
pub async fn cut_source(id: i64) -> Result<ProgramState, String> {
    let body = serde_json::json!({ "source": id });
    let path = "/api/v1/program/cut";
    match crate::api::post_json_status::<_, ProgramState>(path, &body).await {
        Ok(state) => Ok(state),
        // #221: refused (an inactive or scene-less playlist; its button was
        // not disabled yet). Say why: the 409 body's reason code in Slovak
        // (the generic text for a body it cannot read).
        Err((409, answer)) => {
            let reason = serde_json::from_str::<CutRefused>(&answer)
                .map(|r| r.reason)
                .unwrap_or_default();
            Err(format!("Strih odmietnutý: {}", refusal_text(&reason)))
        }
        Err(e) => Err(format!("Strih zlyhal: {}", crate::api::post_error(path, e))),
    }
}

#[component]
pub fn ProgramControl() -> impl IntoView {
    let store = use_context::<DashboardStore>().expect("DashboardStore in context");
    let program = RwSignal::new(ProgramState::default());
    let error = RwSignal::new(None::<String>);

    let cancelled = RwSignal::new(false);
    on_cleanup(move || cancelled.set(true));
    let _poll = Effect::new(move |_| {
        poll_into("/api/v1/program", 1_000, cancelled, program);
    });

    // A Memo, so a poll that returns the same source never re-renders a button.
    let on_program = Memo::new(move |_| program.get().source);
    let input_enabled = Memo::new(move |_| program.get().input.is_source());
    // #360: a Memo, so an unchanged poll never touches the button.
    let share_on = Memo::new(move |_| program.get().share.connected);
    let share_title = Memo::new(move |_| {
        let who = program.get().share.sharer.unwrap_or_default();
        format!("Strih na program — obrazovka zdieľaná z počítača {who}")
    });
    // #215: a Memo, so an unchanged poll never touches the line.
    let transition_label = Memo::new(move |_| program.get().transition.label());
    let on_program_name = move || {
        store
            .playlists
            .with(|all| source_name(on_program.get(), all))
    };

    let cut = move |id: i64| {
        spawn_local(async move {
            match cut_source(id).await {
                Ok(state) => {
                    let _ = program.try_set(state);
                    let _ = error.try_set(None);
                }
                Err(line) => {
                    let _ = error.try_set(Some(line));
                }
            }
        });
    };

    // #248 mockup v2: the cuts grouped Hudba / Prezentácie / Ostatné.
    let cuts = move |pick: fn(shell::CutGroups) -> Vec<sp_core::models::Playlist>| {
        view! {
                <For
                    each=move || pick(shell::cut_groups(&store.playlists.get()))
                    key=|p| (p.id, p.name.clone())
                    children=move |p| {
                        let pid = p.id;
                        let name = p.name.clone();
                        let is_on = move || on_program.get() == Some(pid);
                        // A Memo, so a poll that keeps the refusal never
                        // touches the button.
                        let refusal = Memo::new(move |_| {
                            program.with(|s| s.refusal(pid).map(str::to_string))
                        });
                        view! {
                            <button
                                class="program-cut"
                                class:program-cut-on=is_on
                                data-testid="program-cut"
                                data-playlist-id=pid.to_string()
                                aria-pressed=move || is_on().to_string()
                                prop:disabled=move || refusal.with(Option::is_some)
                                title=move || refusal.with(|r| cut_button_title(r.as_deref()))
                                on:click=move |_| cut(pid)
                            >
                                {name}
                            </button>
                        }
                    }
                />
        }
    };

    view! {
        <section class="program-control" data-testid="program-control">
            <div class="program-head">
                <span class="program-title">"● Na programe"</span>
                <span class="program-source" data-testid="program-source">
                    {move || on_program_name()}
                </span>
                <span class="program-transition" data-testid="program-transition">
                    {move || transition_label.get()}
                </span>
            </div>
            <div class="program-buttons">
                <div class="program-group" data-testid="program-group-music">
                    <span class="program-group-label">"Hudba"</span>
                    {cuts(|g: shell::CutGroups| g.music)}
                </div>
                <Show when=move || store.playlists.with(|all| all.iter().any(|p| p.kind == shell::PRESENTATION_KIND))>
                    <div class="program-group" data-testid="program-group-presentations">
                        <span class="program-group-label">"Prezentácie"</span>
                        {cuts(|g: shell::CutGroups| g.presentations)}
                    </div>
                </Show>
                <div class="program-group" data-testid="program-group-other">
                    <span class="program-group-label">"Ostatné"</span>
                <Show when=move || input_enabled.get()>
                    <button
                        class="program-cut"
                        class:program-cut-on=move || on_program.get() == Some(PROGRAM_INPUT_ID)
                        data-testid="program-cut"
                        data-playlist-id=PROGRAM_INPUT_ID.to_string()
                        aria-pressed=move || (on_program.get() == Some(PROGRAM_INPUT_ID)).to_string()
                        title="Strih na program — vstup NDI z OBS"
                        on:click=move |_| cut(PROGRAM_INPUT_ID)
                    >
                        {PROGRAM_INPUT_LABEL}
                    </button>
                </Show>
                <Show when=move || share_on.get()>
                    <button
                        class="program-cut"
                        class:program-cut-on=move || on_program.get() == Some(PROGRAM_SHARE_ID)
                        data-testid="program-cut"
                        data-playlist-id=PROGRAM_SHARE_ID.to_string()
                        aria-pressed=move || (on_program.get() == Some(PROGRAM_SHARE_ID)).to_string()
                        title=move || share_title.get()
                        on:click=move |_| cut(PROGRAM_SHARE_ID)
                    >
                        {PROGRAM_SHARE_LABEL}
                    </button>
                </Show>
                <button
                    class="program-cut program-cut-blank"
                    class:program-cut-on=move || on_program.get() == Some(PROGRAM_BLANK_ID)
                    data-testid="program-cut"
                    data-playlist-id=PROGRAM_BLANK_ID.to_string()
                    aria-pressed=move || (on_program.get() == Some(PROGRAM_BLANK_ID)).to_string()
                    title="Strih na program — čierna, bez zvuku"
                    on:click=move |_| cut(PROGRAM_BLANK_ID)
                >
                    {PROGRAM_BLANK_LABEL}
                </button>
                </div>
            </div>
            <a class="program-share-link" data-testid="program-share-link" href="/zdielat">
                "Zdieľať obrazovku z tohto počítača…"
            </a>
            <div class="program-error" data-testid="program-error">
                {move || error.get().unwrap_or_default()}
            </div>
        </section>
    }
}
