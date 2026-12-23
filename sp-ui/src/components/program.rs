//! #379: the program for the whole app — ONE state, ONE poll of
//! `GET /api/v1/program`, ONE cut and ONE cut button.
//!
//! `App` calls [`Program::install`] once. The program bar
//! (`program_control.rs`), `/prezentacie`, `/zdielat` and Nastavenia's
//! "Zvukové výstupy" read it from the context; none of them polls.
//!
//! [`CutButton`] draws every button that cuts the program, so the colour has
//! one rule: red (`cut-on`) while the program's source IS the button's
//! source, neutral otherwise. A source the server refuses is disabled with
//! the reason as its tooltip.

use futures::future::{Either, select};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use sp_core::config::{
    PROGRAM_BLANK_ID, PROGRAM_BLANK_LABEL, PROGRAM_INPUT_ID, PROGRAM_INPUT_LABEL, PROGRAM_SHARE_ID,
    PROGRAM_SHARE_LABEL,
};
use sp_core::program_refusal::{cut_button_title, refusal_text};
use wasm_bindgen::JsCast;

use crate::components::audio_outputs::ProgramOutputs;

/// How often the program is read, so a cut made elsewhere (the API,
/// Companion, another browser) shows up here too.
const POLL_MS: u32 = 1_000;
/// An answer later than this is a failed read: one hung request must not stop
/// the app's only poll.
const READ_MS: u32 = 4_000;
/// After this many failed reads in a row nobody knows what is on program, and
/// nothing is red. Every button still cuts.
const LOST_READS: u32 = 3;
/// How long a refused or failed cut is shown.
const ERROR_MS: u32 = 10_000;

/// The part of `GET /api/v1/program` the program bar renders.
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
/// refused cut's 409 body (`{reason, error}`) a cut reads.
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
    fn refusal(&self, pid: i64) -> Option<&str> {
        self.cut_refused
            .as_deref()?
            .iter()
            .find(|r| r.source == pid)
            .map(|r| r.reason.as_str())
    }
}

/// The part of `GET /api/v1/program` → `transition` the program bar renders.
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

/// The part of `GET /api/v1/program` → `input` the program bar renders.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ProgramInput {
    /// The input is enabled in Nastavenia.
    #[serde(default)]
    pub enabled: bool,
    /// The configured NDI source name (empty = nothing to receive).
    #[serde(default)]
    pub source: String,
}

/// The part of `GET /api/v1/program` → `share` the program bar renders.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ProgramShare {
    /// A sharer is connected (the server's cut rule).
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub sharer: Option<String>,
    /// #364: the AirPlay receiver (`None` from a server before it).
    #[serde(default)]
    pub airplay: Option<sp_core::screen_share_airplay::AirplayStatus>,
}

impl ProgramInput {
    /// A program source: enabled with a source name (the server's cut rule).
    pub fn is_source(&self) -> bool {
        self.enabled && !self.source.trim().is_empty()
    }
}

/// The on-program source's name: a playlist's name, the NDI input's,
/// Blank's or the share's label, `#<id>` for a playlist not listed, "nič"
/// for nothing selected. One rule for the program bar and `/zdielat`.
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

/// The ONE program cut (`POST /api/v1/program/cut`), asked by
/// [`Program::cut`]: the new program state, or the operator's Slovak line —
/// "Strih odmietnutý: <why>" for a 409 (the reason code in Slovak), "Strih
/// zlyhal: <error>" for anything else.
async fn cut_source(id: i64) -> Result<ProgramState, String> {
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

/// The app's program, from the context (`expect_context::<Program>()`).
#[derive(Clone, Copy)]
pub struct Program {
    /// `None` until the first answer and once the reads fail ([`LOST_READS`]):
    /// nothing is claimed that the server did not just say.
    pub state: RwSignal<Option<ProgramState>>,
    /// The audio outputs' live state, from the same answer.
    pub outputs: RwSignal<ProgramOutputs>,
    /// #357: `ndi.discoverable.state` from the same answer (`None` until
    /// read, or when the server names none).
    pub ndi_listing: RwSignal<Option<String>>,
    /// The last cut's refusal or failure, in Slovak.
    pub error: RwSignal<Option<String>>,
    /// The source on program. A Memo, so an unchanged poll never touches a
    /// button.
    pub source: Memo<Option<i64>>,
    /// Moves at every cut asked and at every cut answered.
    turn: StoredValue<u64>,
}

impl Program {
    /// The state, its one poll and the context. Called once, by `App`, whose
    /// root never unmounts.
    pub fn install() -> Self {
        let state = RwSignal::new(None::<ProgramState>);
        let program = Self {
            state,
            outputs: RwSignal::new(ProgramOutputs::default()),
            ndi_listing: RwSignal::new(None),
            error: RwSignal::new(None),
            source: Memo::new(move |_| state.with(|s| s.as_ref().and_then(|s| s.source))),
            turn: StoredValue::new(0),
        };
        provide_context(program);
        spawn_local(async move {
            let mut failed = 0;
            loop {
                let turn = program.turn.get_value();
                let answer = crate::api::get::<serde_json::Value>("/api/v1/program");
                let late = gloo_timers::future::TimeoutFuture::new(READ_MS);
                match select(Box::pin(answer), late).await {
                    Either::Left((Ok(body), _)) => {
                        failed = 0;
                        program.read(turn, body);
                    }
                    _ => {
                        failed += 1;
                        if failed == LOST_READS {
                            program.state.set(None);
                        }
                    }
                }
                gloo_timers::future::TimeoutFuture::new(POLL_MS).await;
            }
        });
        program
    }

    /// One poll's answer, asked for at `turn`. The two parts are read apart:
    /// telemetry the dashboard cannot read never stops the cuts.
    fn read(self, turn: u64, body: serde_json::Value) {
        if let Ok(outputs) = ProgramOutputs::deserialize(&body)
            && self.outputs.with_untracked(|o| *o != outputs)
        {
            self.outputs.set(outputs);
        }
        // #357: the listing is telemetry, read whatever the turn.
        let listing = body
            .pointer("/ndi/discoverable/state")
            .and_then(|s| s.as_str())
            .map(str::to_string);
        if self.ndi_listing.with_untracked(|l| *l != listing) {
            self.ndi_listing.set(listing);
        }
        // Asked for before a cut: it may carry the source cut away from.
        if turn != self.turn.get_value() {
            return;
        }
        if let Ok(state) = ProgramState::deserialize(&body)
            && self.state.with_untracked(|s| s.as_ref() != Some(&state))
        {
            self.state.set(Some(state));
        }
    }

    fn next_turn(self) -> u64 {
        self.turn.update_value(|t| *t += 1);
        self.turn.get_value()
    }

    /// Cut the program to `source`, at once. Only the newest cut's answer is
    /// shown.
    pub fn cut(self, source: i64) {
        let mine = self.next_turn();
        // An older cut's refusal must not read as this one's.
        self.error.set(None);
        spawn_local(async move {
            let answer = cut_source(source).await;
            if self.turn.get_value() != mine {
                return;
            }
            let shown = self.next_turn();
            match answer {
                Ok(state) => {
                    self.state.set(Some(state));
                }
                Err(line) => {
                    self.error.set(Some(line));
                    gloo_timers::future::TimeoutFuture::new(ERROR_MS).await;
                    if self.turn.get_value() == shown {
                        self.error.set(None);
                    }
                }
            }
        });
    }
}

/// A button that cuts the program to `source` on one click. Red only while
/// `source` is on program (`cut-on`, `aria-pressed`); disabled with the
/// reason while the server refuses it.
#[component]
pub fn CutButton(
    #[prop(into)] source: Signal<i64>,
    testid: &'static str,
    /// The look: `program-cut` in the bar, `cut-main` for a page's own.
    class: &'static str,
    /// The tooltip while it is not refused (default: "Strih na program").
    #[prop(optional, into)]
    title: Option<Signal<String>>,
    children: Children,
) -> impl IntoView {
    let program = expect_context::<Program>();
    let on = Memo::new(move |_| program.source.get() == Some(source.get()));
    let refusal = Memo::new(move |_| {
        let id = source.get();
        program
            .state
            .with(|s| s.as_ref().and_then(|s| s.refusal(id)).map(str::to_string))
    });
    let tooltip = move || match (refusal.get(), title) {
        (None, Some(title)) => title.get(),
        (why, _) => cut_button_title(why.as_deref()).to_string(),
    };
    // A button clicked with the mouse or a finger gives the focus back: the bar
    // stays on every page, and a later Space (pause, scroll) would cut again.
    let click = move |ev: leptos::ev::MouseEvent| {
        program.cut(source.get_untracked());
        if ev.detail() > 0
            && let Some(button) = ev
                .current_target()
                .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let _ = button.blur();
        }
    };
    view! {
        <button
            type="button"
            class=format!("cut-btn {class}")
            class:cut-on=move || on.get()
            data-testid=testid
            data-playlist-id=move || source.get().to_string()
            aria-pressed=move || on.get().to_string()
            prop:disabled=move || refusal.with(Option::is_some)
            title=tooltip
            on:click=click
            // A held Enter is one cut, not one per repeat. Space never cuts
            // (#380): it is the Player's pause, whatever still has the focus.
            // Firefox clicks at its keyup.
            on:keydown=move |ev| if ev.repeat() && ev.key() == "Enter" { ev.prevent_default() }
            on:keyup=move |ev| if ev.key() == " " { ev.prevent_default() }
        >
            {children()}
        </button>
    }
}
