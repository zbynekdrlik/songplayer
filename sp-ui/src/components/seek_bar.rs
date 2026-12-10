//! #380: the shared Player's seek row and its keys. The rules are pure
//! (`sp_core::scrub`, `sp_core::seek_model`).
//!
//! - Only the place a drag ends on is sent, once, at the release (#200).
//!   The ±10 s buttons and the arrow keys add up from the place SHOWN and are
//!   sent together [`SETTLE_MS`] after the last press. So the pipeline never
//!   gets a place somebody only passed.
//! - While the bar is held, its own place is shown, never a live tick (#194);
//!   after the release the target stands until the pipeline is there (#184).
//! - The range input is for its looks and for assistive technology. The
//!   pointer is read here, because not every browser's own range jumps to a
//!   tap. A press on the knob moves nothing until the pointer does.
//! - A song that changes ends the drag: its place was the last song's.

use leptos::html::Input;
use leptos::prelude::*;
use sp_core::playback::TransportState;
use sp_core::scrub::{KeyAct, along, key_act, knob_hold, pointer_ms};
use sp_core::seek_model::{
    PendingSeek, SEEK_CATCH_UP_MS, format_position, seek_display_ms, seek_target_ms,
};
use wasm_bindgen::JsCast;

use crate::api;
use crate::components::player::now_ms;
use crate::components::scrub_picture::{ScrubBubble, Strips};
use crate::store::DashboardStore;

/// Presses closer than this are one seek.
const SETTLE_MS: u32 = 250;

/// The Player's position: what is shown, and what is asked of the pipeline.
#[derive(Clone, Copy)]
pub struct Seek {
    playlist: i64,
    store: DashboardStore,
    /// A still has nothing to seek in.
    still: Signal<bool>,
    /// Where "Na začiatok" goes: an item's start point, else 0.
    start_ms: Signal<u64>,
    /// The Player's error line. A signal, not a callback: an answer may come
    /// after the page was left.
    error: RwSignal<Option<String>>,
    paused: Memo<bool>,
    pub video_id: Memo<i64>,
    /// The place under the finger, or the one the presses add up to.
    held: RwSignal<Option<u64>>,
    /// A pointer holds the bar.
    pub grabbed: RwSignal<bool>,
    /// Moves at every press and drag: only the newest press's timer sends.
    turn: StoredValue<u32>,
    /// Sent, the pipeline not there yet (#184).
    pending: RwSignal<Option<PendingSeek>>,
    /// Where this page sought to while paused.
    sought: RwSignal<Option<u64>>,
    /// [`Self::sought`] while the video still stands there, paused.
    pub picture: Memo<Option<u64>>,
    pub strips: Strips,
}

impl Seek {
    pub fn new(
        playlist: i64,
        store: DashboardStore,
        still: Signal<bool>,
        start_ms: Signal<u64>,
        error: RwSignal<Option<String>>,
    ) -> Self {
        let info = move || store.now_playing.with(|all| all.get(&playlist).cloned());
        let held = RwSignal::new(None);
        let pending = RwSignal::new(None::<PendingSeek>);
        let sought = RwSignal::new(None::<u64>);
        let paused =
            Memo::new(move |_| info().is_some_and(|i| i.transport == TransportState::Paused));
        let video_id = Memo::new(move |_| info().map_or(0, |i| i.video_id));
        let picture = Memo::new(move |_| {
            let at = sought.get().filter(|_| paused.get())?;
            let live = info().map_or(0, |i| i.position_ms);
            let shown = show(held.get(), live, pending.get());
            // Sought on from another page: that place is not this picture.
            (shown.abs_diff(at) <= SEEK_CATCH_UP_MS).then_some(at)
        });
        let seek = Self {
            playlist,
            store,
            still,
            start_ms,
            error,
            paused,
            video_id,
            held,
            grabbed: RwSignal::new(false),
            turn: StoredValue::new(0),
            pending,
            sought,
            picture,
            strips: Strips::new(),
        };
        Effect::new(move |before: Option<i64>| {
            let video = video_id.get();
            if before.is_some_and(|b| b != video) {
                seek.drop_hold();
                seek.pending.set(None);
                seek.sought.set(None);
                seek.strips.forget();
            }
            video
        });
        Effect::new(move |_| {
            if !paused.get() {
                seek.sought.set(None);
            }
        });
        // The hold ends by the display's own rule (#184, #380). Untracked:
        // only a live report ends it.
        Effect::new(move |_| {
            let live = seek.live_ms();
            let holds = |p: PendingSeek| p.holds(live, now_ms());
            if seek.pending.get_untracked().is_some_and(|p| !holds(p)) {
                seek.pending.set(None);
            }
        });
        seek
    }

    fn live_ms(self) -> u64 {
        let of = |all: &std::collections::HashMap<_, crate::store::NowPlayingInfo>| {
            all.get(&self.playlist).map_or(0, |i| i.position_ms)
        };
        self.store.now_playing.with(of)
    }

    pub fn length_ms(self) -> u64 {
        let of = |all: &std::collections::HashMap<_, crate::store::NowPlayingInfo>| {
            all.get(&self.playlist).map_or(0, |i| i.duration_ms)
        };
        self.store.now_playing.with(of)
    }

    /// Something to seek in.
    fn can(self) -> bool {
        self.length_ms() > 0 && !self.still.get()
    }

    /// The place the bar shows.
    pub fn shown(self) -> u64 {
        show(self.held.get(), self.live_ms(), self.pending.get())
    }

    fn drop_hold(self) {
        self.turn.update_value(|t| *t = t.wrapping_add(1));
        self.grabbed.set(false);
        self.held.set(None);
    }

    /// Ask the pipeline for `target_ms`.
    fn send(self, target_ms: u64) {
        self.drop_hold();
        self.pending.set(Some(PendingSeek {
            from_ms: untrack(|| self.live_ms()),
            target_ms,
            committed_at_ms: now_ms(),
        }));
        if self.paused.get_untracked() {
            self.sought.set(Some(target_ms));
        }
        leptos::task::spawn_local(async move {
            let failed = api::seek_playlist(self.playlist, target_ms).await.err();
            if failed.is_some() && self.sought.try_get_untracked() == Some(Some(target_ms)) {
                let _ = self.sought.try_set(None);
            }
            let line = failed.map(|why| format!("Pretáčanie zlyhalo: {why}"));
            let _ = self.error.try_set(line);
        });
    }

    pub fn to_start(self) {
        if untrack(|| self.can()) {
            let start = self.start_ms.get_untracked();
            self.send(start.min(untrack(|| self.length_ms())));
        }
    }

    /// Move by `delta_ms` from the place shown.
    pub fn nudge(self, delta_ms: i64) {
        // The finger on the bar says where it goes.
        if self.grabbed.get_untracked() || !untrack(|| self.can()) {
            return;
        }
        let from = untrack(|| self.shown());
        self.settle(seek_target_ms(from, delta_ms, untrack(|| self.length_ms())));
    }

    /// Show `target` now, send it when no other press follows.
    fn settle(self, target: u64) {
        self.held.set(Some(target));
        self.turn.update_value(|t| *t = t.wrapping_add(1));
        let mine = self.turn.get_value();
        leptos::task::spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(SETTLE_MS).await;
            if self.turn.try_get_value() == Some(mine) {
                self.send(target);
            }
        });
    }

    /// The Player's keys while it is on the page. They win over a focused
    /// button: a tile just tapped has the focus, and its own Space would start
    /// it over. Enter still presses it. With no song in the Player they are the
    /// page's own.
    pub fn listen(self, has_song: Memo<bool>, play_pause: Callback<()>) {
        // Firefox clicks a button at Space's keyup.
        let took_space = StoredValue::new(false);
        let down = window_event_listener(leptos::ev::keydown, move |ev| {
            let modified = ev.ctrl_key() || ev.alt_key() || ev.meta_key() || ev.shift_key();
            let elsewhere = ev.default_prevented()
                || modified
                || !has_song.get_untracked()
                || belongs_elsewhere(&ev);
            let Some(act) = key_act(&ev.key(), ev.repeat(), elsewhere) else {
                return;
            };
            ev.prevent_default();
            took_space.set_value(ev.key() == " ");
            match act {
                KeyAct::Nudge(ms) => self.nudge(ms),
                KeyAct::ToStart => self.to_start(),
                KeyAct::PlayPause => play_pause.run(()),
                KeyAct::Held => {}
            }
        });
        let up = window_event_listener(leptos::ev::keyup, move |ev| {
            if ev.key() == " " && took_space.get_value() {
                took_space.set_value(false);
                ev.prevent_default();
            }
        });
        on_cleanup(move || {
            down.remove();
            up.remove();
        });
    }
}

fn show(held: Option<u64>, live_ms: u64, pending: Option<PendingSeek>) -> u64 {
    seek_display_ms(
        held.is_some(),
        held.unwrap_or(0),
        live_ms,
        pending,
        now_ms(),
    )
}

/// The key is for a field (text, a fader, a list; the seek bar is the
/// Player's own), an open menu's item or an open dialog.
fn belongs_elsewhere(ev: &leptos::ev::KeyboardEvent) -> bool {
    const FIELDS: &str = "input:not(.player-seek), textarea, select, [contenteditable], .pres-menu";
    const DIALOGS: &str = "dialog[open], [role=dialog], [aria-modal=true]";
    let target = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
    let in_field = target.is_some_and(|el| matches!(el.closest(FIELDS), Ok(Some(_))));
    in_field || matches!(document().query_selector(DIALOGS), Ok(Some(_)))
}

/// The bar with its bubble, and the buttons under it.
#[component]
pub fn SeekRow(seek: Seek, has_content: Memo<bool>) -> impl IntoView {
    let bar = NodeRef::<Input>::new();
    // How far from the knob's centre the pointer took it.
    let hold = StoredValue::new(0.0_f64);
    // Which pointer: a mouse that moves during a finger's drag is not it.
    let pointer = StoredValue::new(0_i32);
    let mine = move |ev: &leptos::ev::PointerEvent| {
        seek.grabbed.get_untracked() && ev.pointer_id() == pointer.get_value()
    };
    // `x` on the bar, and the bar's width.
    let on_bar = move |ev: &leptos::ev::PointerEvent| {
        let rect = bar.get_untracked()?.get_bounding_client_rect();
        Some((f64::from(ev.client_x()) - rect.left(), rect.width()))
    };
    let length = move || untrack(|| seek.length_ms());
    let on_down = move |ev: leptos::ev::PointerEvent| {
        if ev.button() != 0
            || seek.grabbed.get_untracked()
            || !has_content.get_untracked()
            || length() == 0
        {
            return;
        }
        let Some((x, width)) = on_bar(&ev) else {
            return;
        };
        // Without the capture its release may never reach the bar: no hold.
        let captured = bar
            .get_untracked()
            .is_some_and(|bar| bar.set_pointer_capture(ev.pointer_id()).is_ok());
        if !captured {
            return;
        }
        // The keys go to the Player now, not to a field left behind.
        let left = document().active_element();
        if let Some(left) = left.and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok()) {
            let _ = left.blur();
        }
        let finger = ev.pointer_type() != "mouse";
        let shown = untrack(|| seek.shown());
        seek.drop_hold();
        seek.strips.held();
        match knob_hold(x, width, shown, length(), finger) {
            Some(off) => hold.set_value(off),
            None => {
                hold.set_value(0.0);
                seek.held.set(Some(pointer_ms(x, width, length())));
            }
        }
        pointer.set_value(ev.pointer_id());
        seek.grabbed.set(true);
    };
    let on_move = move |ev: leptos::ev::PointerEvent| {
        if mine(&ev)
            && let Some((x, width)) = on_bar(&ev)
        {
            let ms = pointer_ms(x - hold.get_value(), width, length());
            if seek.held.get_untracked() != Some(ms) {
                seek.held.set(Some(ms));
            }
        }
    };
    let on_up = move |ev: leptos::ev::PointerEvent| {
        if mine(&ev) {
            match seek.held.get_untracked() {
                Some(ms) => seek.send(ms),
                None => seek.drop_hold(),
            }
        }
    };
    // A release the bar missed (the window lost the focus, a capture taken
    // away) ends the hold, so the bar is never left held and dead.
    let window_up = window_event_listener(leptos::ev::pointerup, on_up);
    let window_cancel = window_event_listener(leptos::ev::pointercancel, move |ev| {
        if mine(&ev) {
            seek.drop_hold();
        }
    });
    let window_blur = window_event_listener(leptos::ev::blur, move |_| seek.drop_hold());
    on_cleanup(move || {
        window_up.remove();
        window_cancel.remove();
        window_blur.remove();
    });
    let off = move || !has_content.get();
    view! {
        <div
            class="seek-box"
            style=move || format!("--at: {:.4}", along(seek.shown(), seek.length_ms()))
        >
            <ScrubBubble seek=seek />
            <input
                type="range"
                class="player-seek"
                data-testid="player-seek"
                aria-label="Pozícia"
                node_ref=bar
                min="0"
                max=move || seek.length_ms().to_string()
                step="1000"
                prop:value=move || seek.shown().to_string()
                prop:disabled=off
                on:pointerdown=on_down
                on:pointermove=on_move
                on:pointerup=on_up
                on:pointercancel=move |ev| if mine(&ev) { seek.drop_hold() }
                on:lostpointercapture=move |ev| if mine(&ev) { seek.drop_hold() }
                // The browser's own drag of the range: the pointer is read above.
                on:mousedown=move |ev| ev.prevent_default()
                on:touchstart=move |ev| ev.prevent_default()
                // The range's own keys (up, down, a page) and assistive
                // technology. Its End would end the song.
                on:keydown=move |ev| if ev.key() == "End" { ev.prevent_default() }
                on:input=move |ev| if let Ok(ms) = event_target_value(&ev).parse() {
                    seek.held.set(Some(ms));
                }
                on:change=move |_| if let (false, Some(ms)) =
                    (seek.grabbed.get_untracked(), seek.held.get_untracked())
                {
                    seek.settle(ms);
                }
            />
        </div>
        <div class="player-seek-controls">
            <button
                type="button"
                class="player-btn"
                data-testid="player-start"
                title="Na začiatok (Home)"
                prop:disabled=off
                on:click=move |_| seek.to_start()
            >
                "Na začiatok"
            </button>
            <button
                type="button"
                class="player-btn"
                data-testid="player-back10"
                title="Pretočiť o 10 s späť (šípka vľavo: 5 s)"
                prop:disabled=off
                on:click=move |_| seek.nudge(-10_000)
            >
                "−10 s"
            </button>
            <span class="player-pos" data-testid="player-pos">
                {move || {
                    format!(
                        "{} / {}",
                        format_position(seek.shown()),
                        format_position(seek.length_ms()),
                    )
                }}
            </span>
            <button
                type="button"
                class="player-btn"
                data-testid="player-fwd10"
                title="Pretočiť o 10 s vpred (šípka vpravo: 5 s)"
                prop:disabled=off
                on:click=move |_| seek.nudge(10_000)
            >
                "+10 s"
            </button>
        </div>
    }
}
