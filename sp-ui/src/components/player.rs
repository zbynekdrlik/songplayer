//! #194: the ONE playback surface of the app.
//!
//! `Player(playlist_id)` is rendered identically wherever something can play —
//! the Dashboard, Live, Dabing and the presentations. It composes the
//! existing pieces (now-playing + on/off-program badge, the seek row and the
//! keys of `seek_bar.rs`, transport, playback-mode select, the click-to-start live A/V preview,
//! and the shared `Mixer` through the karaoke or dub adapter chosen from the
//! PLAYING item) so the three pages can never drift apart again.
//!
//! Every test id is set INSIDE this component (`player-*`), never injected by a
//! caller — one convention on every page.

use leptos::prelude::*;
use serde::Serialize;
use sp_core::playback::{PlaybackMode, TransportState};
use sp_core::player_view::{self, NowPlayingView, PreviewView};
use sp_core::preview_lag::preview_lag_display;
use sp_core::web_page::page_note;

use crate::api;
use crate::components::live_mixer::LiveMixer;
use crate::components::lyrics_view::LyricsView;
use crate::components::preview_video::PreviewVideo;
use crate::components::scrub_picture::PausedPicture;
use crate::components::seek_bar::{Seek, SeekRow};
use crate::components::web_page_view::PageView;
use crate::store::DashboardStore;

#[derive(Serialize)]
struct SetModeBody {
    mode: String,
}

/// Current wall-clock time in ms from the browser's monotonic `performance`
/// clock (immune to system-clock jumps), used to age out a pending seek's
/// display hold (#184). sp-ui has no `js-sys` dep, so this reads the already-
/// present `web-sys` `Performance` clock; `0` if the clock is unavailable (never
/// in the running CSR app — the display rule just falls back to the live
/// position, which is the safe default).
pub(crate) fn now_ms() -> u64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or(0.0) as u64
}

/// #266: what playlist `pid`'s live-preview slot may do — ONE pure rule
/// (`sp_core::player_view::preview_slot`): a preview is offered only while
/// the pipeline DECODES a song (its own transport plays, #201, on program or
/// off — preparing a dub on the Dabing page before cutting it in included).
/// It read the scene-aware `state` (`Playing | WaitingForScene` + a song), so
/// a PAUSED playlist off program offered a preview that could only stay
/// black (the owner's ytslow at PP). A Memo (Rule 1): a position tick never
/// re-runs the slot. #279 P3a: a song decoded GPU-resident (its health row's
/// `gpu_decoded`, the 1 Hz poll) gives the preview taps no picture before
/// P3b, so the slot says so (`player_view::gpu_preview`) instead of offering
/// a preview that would stay black. Out of `Player` (review round 5), which
/// is long.
fn preview_slot_memo(
    store: DashboardStore,
    pid: i64,
    state_known: Memo<bool>,
    has_content: Memo<bool>,
) -> Memo<player_view::PreviewSlot> {
    let gpu_decoded = Memo::new(move |_| {
        store
            .ndi_health
            .get()
            .iter()
            .any(|o| o.playlist_id == pid && o.gpu_decoded)
    });
    Memo::new(move |_| {
        let (state, transport) = store
            .now_playing
            .get()
            .get(&pid)
            .map(|i| (i.state, i.transport))
            .unwrap_or_default();
        let slot =
            player_view::preview_slot(state_known.get(), has_content.get(), state, transport);
        player_view::gpu_preview(slot, gpu_decoded.get())
    })
}

/// `presentation` (#362 page redesign, mockup `presentations-v1.html`): the
/// Player of a presentation — no ⏮ / ⏭ / play mode (nothing starts an item by
/// itself; the page plays the next tile), no mixer and no lyrics; while the
/// playing item is a still (`Signal` true) no seek row, one line instead.
/// `shown_ms` (#376) gets the position the seek row shows, and the children
/// stand under the transport, next to the bar they are set by. `start_ms`
/// (#380) is where "Na začiatok" goes (default 0:00). `opened` (#415): the web
/// page item the operator opened to prepare it; the Player empties it when
/// that page plays or is closed.
#[component]
pub fn Player(
    playlist_id: i64,
    #[prop(optional)] presentation: Option<Signal<bool>>,
    #[prop(optional)] shown_ms: Option<RwSignal<u64>>,
    #[prop(optional)] start_ms: Option<Signal<u64>>,
    #[prop(optional)] opened: Option<RwSignal<Option<i64>>>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    let is_presentation = presentation.is_some();
    let store = use_context::<DashboardStore>().expect("DashboardStore in context");
    let pid = playlist_id;
    // #415: the web page that plays (its health row, the 1 Hz poll). Pause,
    // seek and the volume are the page's own.
    let page = Memo::new(move |_| {
        let rows = store.ndi_health.get().into_iter();
        rows.filter(|o| o.playlist_id == pid).find_map(|o| o.web_page)
    });
    let page_item = Memo::new(move |_| page.with(|p| p.as_ref().map(|p| p.item_id)));
    let still = move || page_item.get().is_some() || presentation.is_some_and(|s| s.get());

    // --- now-playing derivations (each subscribes to store.now_playing) ---
    let np = move || store.now_playing.get().get(&pid).cloned();
    // #194 hotfix: a `Memo`, not a plain closure. A plain closure re-subscribes
    // to `store.now_playing` and re-runs on EVERY position tick, so any slot
    // closure that read `has_content()` (the mixer slot) re-created its child
    // twice a second — resetting a mid-drag fader. A `Memo` only propagates when
    // the boolean actually flips, so a position tick no longer touches the slot.
    let has_content =
        Memo::new(move |_| np().map(|i| i.has_now_playing_content()).unwrap_or(false));
    // #225: the server told this playlist's state since the page loaded (its
    // on-connect replay tells every playlist's). Until then the Player claims
    // nothing — no "Nič nehrá", no "Nehrá", no program badge.
    let state_known = Memo::new(move |_| np().is_some_and(|i| i.state_known));
    let song = move || np().map(|i| i.song).unwrap_or_default();
    let artist = move || np().map(|i| i.artist).unwrap_or_default();
    let state = move || np().map(|i| i.state).unwrap_or_default();
    let transport = move || np().map(|i| i.transport).unwrap_or_default();
    let mode = move || np().map(|i| i.mode).unwrap_or_default();

    // #225: what the now-playing area may show — a song, "Nič nehrá" only once
    // told nothing plays, else "Načítavam…" (not told yet, or it plays and its
    // song has not arrived). A Memo, so a position tick never re-runs the
    // mixer slot (Rule 1).
    let np_view = Memo::new(move |_| {
        player_view::now_playing_view(state_known.get(), has_content.get(), transport())
    });

    // #201: the play/pause label follows the pipeline's own TRANSPORT state, not
    // the scene-aware `state` — a dub decoding OFF program (state
    // WaitingForScene, transport Playing) reads `⏸ Pauza` and a click posts
    // /pause. On/off-program shows only in the badge (the WS state, #225).
    let is_playing = Memo::new(move |_| matches!(transport(), TransportState::Playing));

    // #266 / #279 P3a: what the live-preview slot may do (`preview_slot_memo`).
    let preview_slot = preview_slot_memo(store, pid, state_known, has_content);

    // Playback-command errors (play / pause / skip / prev / seek / mode) surface
    // here as Slovak text and clear on the next successful command.
    let player_error = RwSignal::new(None::<String>);

    // #229: this playlist's videos that failed to open in a row (its health
    // row's `open_failures`, the 1 Hz poll of `store.ndi_health`): the reason
    // a black program has. The line is mounted by a Memo (Rule 1); only its
    // text follows the poll, whose `retry_in_ms` (read on the server's clock)
    // moves the countdown.
    let open_failures = move || {
        store
            .ndi_health
            .get()
            .into_iter()
            .find(|o| o.playlist_id == pid)
            .and_then(|o| o.open_failures)
    };
    let failing = Memo::new(move |_| open_failures().is_some());
    let retry_pending = Memo::new(move |_| open_failures().is_some_and(|f| f.retry_pending()));
    // ROZHODNUTÉ 6029773698: the engine says whether the pending retry
    // belongs to SP-program's source (set when armed, refreshed by an ON
    // that sent no Play).
    let retry_on_program =
        Memo::new(move |_| open_failures().is_some_and(|f| f.retry_on_program()));

    // #221 L4b: "Hrá mimo programu" for a playlist playing off program
    // (`sp_core::player_view::state_label`); "—" until the state is known.
    // #229: "Čaká na ďalší pokus" while the retry of failed opens waits.
    let state_label = move || {
        player_view::player_state_label(
            state_known.get(),
            state(),
            transport(),
            retry_pending.get(),
        )
    };

    // #225: the badge reads the SAME live WS state as the state label (`Playing`
    // = on program, #170), so a cut flips both in one render. It used to read
    // `store.ndi_health` — the 1 Hz poll of the server's 5 s health sample —
    // and lagged the cut by up to ~5 s. A `Memo`, so a position tick never
    // re-renders it. #229: while a retry of SP-program's source waits (the
    // health row's `open_failures`, the 1 Hz poll), "● Na programe — čaká na
    // ďalší pokus", by the label's own rule; the retry of a playlist played
    // off program (a ▶ off air) keeps "○ Mimo programu".
    let badge = Memo::new(move |_| {
        player_view::player_program_badge(
            state_known.get(),
            state(),
            transport(),
            retry_on_program.get(),
        )
    });

    // --- transport (each command reports failure into `player_error`) ---
    let report = move |ctx: &'static str, r: Result<(), String>| match r {
        Ok(()) => player_error.set(None),
        Err(e) => player_error.set(Some(format!("{ctx}: {e}"))),
    };
    let play_pause = move || {
        let playing = is_playing.get_untracked();
        leptos::task::spawn_local(async move {
            let action = if playing { "pause" } else { "play" };
            let r = api::post_empty(&format!("/api/v1/playback/{pid}/{action}")).await;
            report(
                if playing {
                    "Pauza zlyhala"
                } else {
                    "Prehrávanie zlyhalo"
                },
                r,
            );
        });
    };
    let do_prev = move |_| {
        leptos::task::spawn_local(async move {
            let r = api::post_empty(&format!("/api/v1/playback/{pid}/previous")).await;
            report("Predošlá zlyhala", r);
        });
    };
    let do_skip = move |_| {
        leptos::task::spawn_local(async move {
            let r = api::post_empty(&format!("/api/v1/playback/{pid}/skip")).await;
            report("Ďalšia zlyhala", r);
        });
    };
    // #225: a refused mode change is no state change, so nothing re-applies
    // the select's `prop:value` and the DOM keeps the operator's unsaved pick.
    // Bumping this on a refusal re-runs that closure, which writes the told
    // mode back into the select.
    let mode_refused = RwSignal::new(0_u32);
    let on_mode = move |ev: leptos::ev::Event| {
        let val = event_target_value(&ev);
        let mode = PlaybackMode::from_str_lossy(&val);
        let body = SetModeBody {
            mode: mode.as_str().to_string(),
        };
        leptos::task::spawn_local(async move {
            let r = api::put_json_empty(&format!("/api/v1/playback/{pid}/mode"), &body).await;
            if r.is_err() {
                mode_refused.update(|n| *n = n.wrapping_add(1));
            }
            report("Zmena režimu zlyhala", r);
        });
    };

    // --- #380: the seek row, its pictures and the Player's keys ---
    let seek = Seek::new(
        pid,
        store,
        Signal::derive(still),
        start_ms.unwrap_or_else(|| Signal::derive(|| 0)),
        player_error,
    );
    if let Some(shown_ms) = shown_ms {
        Effect::new(move |_| shown_ms.set(seek.shown()));
    }
    let has_song =
        Memo::new(move |_| has_content.get() && state_known.get() && page_item.get().is_none());
    seek.listen(has_song, Callback::new(move |()| play_pause()));

    // --- preview (click-to-start; offered only while the pipeline decodes) ---
    let preview_on = RwSignal::new(false);
    // #266: what the slot shows (`player_view::preview_view`), a Memo over its
    // own last value: a NEW preview mounts only where one is offered; a
    // preview the operator started stays mounted through a pause — the same
    // element holds its last picture (#221 A1, the #184 owner path) and plays
    // on at the resume, never re-created; a paused card never mounts one (it
    // would get no picture: black).
    let preview_view = Memo::new(move |shown: Option<&PreviewView>| {
        player_view::preview_view(
            preview_slot.get(),
            preview_on.get(),
            matches!(shown, Some(PreviewView::Video)),
        )
    });
    // #415: a web page is worked with in the slot itself. One opened to
    // prepare it stays when it goes live, and from then on follows what plays.
    let opened = opened.unwrap_or_else(|| RwSignal::new(None));
    // ONE memo of both: a closure that read `preview_view` and a memo made of
    // it missed its changes (the slot stayed empty).
    let slot_shows = Memo::new(move |_| {
        let view = preview_view.get();
        match player_view::page_in_slot(view, opened.get(), page_item.get()) {
            // One value for a page, or it were made anew when it goes live.
            Some(item) => (Some(item), PreviewView::Video),
            None => (None, view),
        }
    });
    // A person asked for the view that is mounted next; one that follows the
    // program takes no page out of another hand.
    let by_click = StoredValue::new(false);
    Effect::new(move |_| {
        if opened.get().is_some() && opened.get() == page_item.get() {
            by_click.set_value(slot_shows.get_untracked().0 != opened.get_untracked());
            preview_on.set(true);
            opened.set(None);
        }
    });
    // #184 round F/G: the latest picture lag (seconds behind the wall) the
    // preview shim reported (beacon lag or ping/pong transport lag, whichever is
    // worse); the readout shows only at ≥ 3 s.
    let preview_lag = RwSignal::new(0.0_f64);
    // Fold the raw shim reports (which arrive ~4×/s from the pump tick) into the
    // DISPLAYED readout (Option<i64>). A Memo only propagates when that value
    // changes, so the span re-renders on a real change, not on every tick — the
    // shared sp-ui rule that a slot closure reads a Memo, not a chatty signal.
    let preview_lag_readout = Memo::new(move |_| {
        if slot_shows.get() == (None, PreviewView::Video) {
            preview_lag_display(preview_lag.get())
        } else {
            None
        }
    });
    // The operator's preview ends only when its playlist plays nothing any
    // more (`PreviewSlot::ends_preview`). #225 review round 3: never while the
    // state is unknown — a reconnect forgets every playlist until its replay
    // lands, so a running preview comes back by itself instead of the
    // operator clicking "▶ Živý náhľad" again after every deploy. #266: nor
    // at a pause — it plays on at the resume.
    Effect::new(move |_| {
        if preview_slot.get().ends_preview() {
            preview_on.set(false);
        }
    });

    // --- mixer slot: the ONE LiveMixer (#184 round G). It reads the playing item
    // (its stems + dub readiness) from `store.now_playing` + the app-wide
    // `store.dabing` itself, so it renders identically on every page and stays
    // mounted across position ticks (its channel shape is Memo-gated internally).

    view! {
        <div class="player" data-testid="player">
            <div class="player-head">
                <div class="player-titles">
                    <span class="player-title" data-testid="player-title">
                        {move || player_view::player_title(np_view.get(), &song(), &artist())}
                    </span>
                    <span class="player-state" data-testid="player-state">
                        {state_label}
                    </span>
                </div>
                <span
                    class="player-program-badge"
                    class:on=move || badge.get().is_on_program()
                    data-testid="player-program-badge"
                >
                    {move || badge.get().label()}
                </span>
            </div>

            // --- error line: a failed command surfaces here, clears on success ---
            {move || {
                player_error
                    .get()
                    .map(|e| {
                        view! {
                            <div class="player-error" data-testid="player-error">
                                {e}
                            </div>
                        }
                    })
            }}

            // --- #229: why the program is black: the videos cannot be opened ---
            {move || {
                failing
                    .get()
                    .then(|| {
                        view! {
                            <div class="player-open-failures" data-testid="player-open-failures">
                                {move || {
                                    open_failures()
                                        .map(|f| player_view::open_failures_line(&f))
                                        .unwrap_or_default()
                                }}
                            </div>
                        }
                    })
            }}

            <div class="player-still" data-testid="player-still" class:player-hidden=move || !still()>
                {move || match page.get() {
                    None => "Obrázok — drží sa, kým neťukneš na ďalšiu položku.".to_string(),
                    Some(p) => page_note(&p.state, p.reason.as_deref())
                        .unwrap_or_else(|| "Webová stránka — ovláda sa v náhľade.".to_string()),
                }}
            </div>
            // --- seek row (the range IS the progress; no second bar) ---
            <div class="player-seek-row" class:player-hidden=still>
                <SeekRow seek=seek has_content=has_content />
            </div>

            // --- transport ---
            <div class="player-transport">
                <button
                    type="button"
                    class="player-btn"
                    class:player-hidden=is_presentation
                    data-testid="player-prev"
                    title="Predošlá"
                    on:click=do_prev
                >
                    "⏮ Predošlá"
                </button>
                <button
                    type="button"
                    class="player-btn player-btn-primary"
                    data-testid="player-playpause"
                    title=move || player_view::play_pause(state_known.get(), is_playing.get()).1
                    prop:disabled=move || !state_known.get() || page_item.get().is_some()
                    on:click=move |_| play_pause()
                >
                    // #225 review round 4: "⏯", disabled, until the state is
                    // known — no "▶ Prehrať" for a playlist that plays.
                    {move || player_view::play_pause(state_known.get(), is_playing.get()).0}
                </button>
                <button
                    type="button"
                    class="player-btn"
                    class:player-hidden=is_presentation
                    data-testid="player-skip"
                    title="Ďalšia"
                    on:click=do_skip
                >
                    "⏭ Ďalšia"
                </button>
                <select
                    class="player-mode"
                    class:player-hidden=is_presentation
                    data-testid="player-mode"
                    title="Režim prehrávania"
                    // #225 review round 4: "—", disabled, until the mode is
                    // told — never the default "Plynulo" as if it were known.
                    prop:value=move || {
                        mode_refused.track();
                        player_view::mode_value(state_known.get(), mode()).to_string()
                    }
                    prop:disabled=move || !state_known.get()
                    on:change=on_mode
                >
                    <option value="" disabled hidden>"—"</option>
                    <option value="continuous">"Plynulo"</option>
                    <option value="single">"Jedna skladba"</option>
                    <option value="loop">"Opakovať"</option>
                </select>
            </div>

            {children.map(|children| children())}

            // --- live A/V preview slot (click-to-start; offered only while the
            // pipeline decodes, incl. an off-program dub on the Dabing page; a
            // paused or idle playlist's slot says why it offers none, #266) ---
            <div class="player-preview">
                {move || match slot_shows.get() {
                    (Some(item), _) => {
                        let clicked = by_click.get_value() || opened.get_untracked() == Some(item);
                        by_click.set_value(false);
                        view! {
                            <PageView
                                presentation=pid
                                item=item
                                clicked=clicked
                                plays=Signal::derive(move || page_item.get() == Some(item))
                                on_stop=Callback::new(move |_| {
                                    opened.set(None);
                                    preview_on.set(false);
                                })
                            />
                        }
                            .into_any()
                    }
                    (None, PreviewView::Video) => {
                        by_click.set_value(false);
                        view! {
                            <PreviewVideo
                                playlist_id=pid
                                on_stop=Callback::new(move |_| preview_on.set(false))
                                on_lag=Callback::new(move |s: f64| preview_lag.set(s))
                            />
                        }
                            .into_any()
                    }
                    (None, PreviewView::Start) => {
                        view! {
                            <div class="preview-placeholder" data-testid="preview-placeholder">
                                <button
                                    type="button"
                                    class="preview-btn preview-start-btn"
                                    data-testid="preview-start"
                                    on:click=move |_| {
                                        preview_lag.set(0.0);
                                        by_click.set_value(true);
                                        preview_on.set(true);
                                    }
                                >
                                    "▶ Živý náhľad"
                                </button>
                            </div>
                        }
                            .into_any()
                    }
                    (None, PreviewView::Placeholder) => {
                        view! {
                            <div class="preview-placeholder" data-testid="preview-placeholder">
                                {move || preview_slot.get().text()}
                            </div>
                        }
                            .into_any()
                    }
                }}
                // #380: where a paused video was sought to, over the slot.
                <PausedPicture seek=seek />
                // #184 round F: the lag readout — shown only while the preview is
                // mounted AND the picture is ≥ 3 s behind the wall (the pure
                // sp_core threshold), so the owner sees at a glance that the
                // PICTURE is late, not the control he just moved.
                {move || {
                    preview_lag_readout
                        .get()
                        .map(|n| {
                            view! {
                                <span class="preview-lag" data-testid="preview-lag">
                                    {format!("náhľad mešká {n} s")}
                                </span>
                            }
                        })
                }}
            </div>

            // --- mixer slot: collapses to one line when nothing plays (or,
            // #225, while the playlist's state / song is not known yet); the
            // faders/presets appear only with a playing item, and the adapter
            // follows that item (dub row → dub mixer, else stems mixer) ---
            <div class="player-mixer" class:player-hidden=is_presentation>
                {move || match np_view.get() {
                    NowPlayingView::Song => {
                        // #184 round G: the ONE LiveMixer follows the playing item
                        // (song stems / dub) itself — one strip, every page.
                        view! { <LiveMixer playlist_id=pid /> }.into_any()
                    }
                    NowPlayingView::Idle => {
                        view! {
                            <div class="player-mixer-idle" data-testid="player-mixer-idle">
                                "Mixér — nič nehrá"
                            </div>
                        }
                            .into_any()
                    }
                    NowPlayingView::Pending => {
                        view! {
                            <div class="player-mixer-pending" data-testid="player-mixer-pending">
                                "Mixér — načítavam…"
                            </div>
                        }
                            .into_any()
                    }
                }}
            </div>

            // --- lyrics slot: the ONE shared LyricsView (compact karaoke
            // preview) — identical on Dashboard, Live and Dabing; the dub's
            // subtitles arrive over the same now-playing WS lines (#194 r3c).
            <div class="player-lyrics" class:player-hidden=is_presentation>
                <LyricsView playlist_id=pid />
            </div>
        </div>
    }
}
