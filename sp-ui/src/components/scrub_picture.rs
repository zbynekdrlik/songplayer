//! #380: the pictures of scrubbing: the bubble over the held bar, and the
//! place a paused video was sought to. Both live in this page only; nothing
//! here reaches the pipeline.
//!
//! The server makes a strip of ten pictures the first time it is asked
//! (`sp_core::scrub`, about a second). So a page asks only while the bar is
//! held, one strip at a time, the one under the finger first. Until it is
//! there the bubble shows the time alone.

use leptos::html::Img;
use leptos::prelude::*;
use sp_core::scrub::{PICTURES, Place, STRIPS, next_strip, place};
use sp_core::seek_model::format_position;

use crate::components::seek_bar::Seek;

/// The strips of the video in the Player.
#[derive(Clone, Copy)]
pub struct Strips {
    ready: RwSignal<[bool; STRIPS]>,
    /// The strip on its way.
    asking: RwSignal<Option<usize>>,
    /// One did not come: no more are asked for until the bar is held again.
    refused: RwSignal<bool>,
}

impl Strips {
    pub fn new() -> Self {
        Self {
            ready: RwSignal::new([false; STRIPS]),
            asking: RwSignal::new(None),
            refused: RwSignal::new(false),
        }
    }

    /// Another video came into the Player.
    pub fn forget(self) {
        self.ready.set([false; STRIPS]);
        self.asking.set(None);
        self.refused.set(false);
    }

    /// The bar was taken hold of.
    pub fn held(self) {
        self.refused.set(false);
    }

    fn ask(self, under: usize) {
        if self.asking.get().is_none() && !self.refused.get() {
            let next = self.ready.with(|ready| next_strip(under, ready));
            if next.is_some() {
                self.asking.set(next);
            }
        }
    }
}

fn strip_url(video: i64, strip: usize) -> String {
    format!("/api/v1/videos/{video}/scrub/{strip}")
}

/// One small picture: the strip moved so that only `picture` is in the box.
fn moved(at: Place) -> String {
    let tenth = 100.0 / PICTURES as f64;
    format!("transform: translateX(-{}%)", at.picture as f64 * tenth)
}

/// A picture still on its way when its element goes would call a dropped
/// handler: the download ends first.
fn end_with_its_element() -> NodeRef<Img> {
    let img = NodeRef::<Img>::new();
    on_cleanup(move || {
        if let Some(Some(img)) = img.try_get_untracked() {
            let _ = img.remove_attribute("src");
        }
    });
    img
}

/// Over the bar while it is held: the time, and the picture of that place.
#[component]
pub fn ScrubBubble(seek: Seek) -> impl IntoView {
    let strips = seek.strips;
    let here = Memo::new(move |_| place(seek.shown(), seek.length_ms()));
    Effect::new(move |_| {
        if seek.grabbed.get()
            && let Some(here) = here.get()
        {
            strips.ask(here.strip);
        }
    });
    let shown = move |strip: usize| {
        here.get().is_some_and(|h| h.strip == strip) && strips.ready.with(|r| r[strip])
    };
    let has_picture = move || here.get().is_some_and(|h| shown(h.strip));
    view! {
        <div
            class="scrub-bubble"
            class:held=move || seek.grabbed.get()
            data-testid="scrub-bubble"
        >
            <div class="scrub-box" class:player-hidden=move || !has_picture() data-testid="scrub-picture">
                // The strips here and the one on its way. Keyed, so a strip
                // keeps its element (and its download).
                <For
                    each=move || {
                        let video = seek.video_id.get();
                        let asking = strips.asking.get();
                        let ready = strips.ready.get();
                        (0..STRIPS)
                            .filter(|s| ready[*s] || asking == Some(*s))
                            .map(|s| (video, s))
                            .collect::<Vec<_>>()
                    }
                    key=|key| *key
                    children=move |(video, strip)| {
                        let mine = move || {
                            seek.video_id.get_untracked() == video
                                && strips.asking.get_untracked() == Some(strip)
                        };
                        view! {
                            <img
                                node_ref=end_with_its_element()
                                class="scrub-strip"
                                class:player-hidden=move || !shown(strip)
                                src=strip_url(video, strip)
                                alt=""
                                data-strip=strip.to_string()
                                style=move || here.get().map(moved).unwrap_or_default()
                                on:load=move |_| if mine() {
                                    strips.ready.update(|r| r[strip] = true);
                                    strips.asking.set(None);
                                }
                                on:error=move |_| if mine() {
                                    strips.refused.set(true);
                                    strips.asking.set(None);
                                }
                            />
                        }
                    }
                />
            </div>
            <span class="scrub-time" data-testid="scrub-time">
                {move || format_position(seek.shown())}
            </span>
        </div>
    }
}

/// In the preview's box while a paused video stands where it was sought to:
/// the strip's small picture at once, then the exact one.
#[component]
pub fn PausedPicture(seek: Seek) -> impl IntoView {
    let video = seek.video_id;
    let at = seek.picture;
    let here = Memo::new(move |_| place(at.get()?, seek.length_ms()));
    // The exact picture of `at` is there.
    let exact = RwSignal::new(false);
    Effect::new(move |_| {
        (video.track(), at.track());
        exact.set(false);
    });
    let small = move || {
        here.get()
            .filter(|h| seek.strips.ready.with(|ready| ready[h.strip]))
    };
    let is_exact = move || at.get().is_some() && exact.get();
    view! {
        <div
            class="paused-picture"
            class:player-hidden=move || small().is_none() && !is_exact()
            data-testid="paused-picture"
            data-exact=move || is_exact().to_string()
        >
            <img
                class="scrub-strip"
                class:player-hidden=move || small().is_none()
                src=move || small().map(|h| strip_url(video.get(), h.strip))
                alt=""
                style=move || small().map(moved).unwrap_or_default()
            />
            <img
                node_ref=end_with_its_element()
                class="paused-exact"
                class:player-hidden=move || !is_exact()
                // Another place ends the download of the one before.
                src=move || at.get().map(|ms| format!("/api/v1/videos/{}/scrub/at/{ms}", video.get()))
                alt=""
                on:load=move |_| exact.set(true)
            />
            <span class="paused-note">
                {move || at.get().map(|ms| format!("Pozastavené na {} · obraz len tu", format_position(ms)))}
            </span>
        </div>
    }
}
