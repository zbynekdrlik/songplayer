//! #362: `/prezentacie` — prepare a presentation and play it by a click.
//!
//! Layout (owner 8.12.2026, mockup `docs/mockups/presentations-v1.html`):
//! the presentations on the left (the shared picker), the chosen one on the
//! right — its name, ONE big "Na program", a ⋯ menu with "Zmazať", then its
//! items as TILES (a thumbnail from `…/items/{item}/thumb`, the kind and the
//! length on it, a purple frame for the one playing off program, red on
//! program; a tap plays it, the title is renamed in place, a drag or the
//! tile's ⋯ moves it), an "add" tile (files / YouTube link) with each upload's
//! progress, and the shared Player in its presentation variant.
//!
//! - The ONE playlist chooser (`PlaylistPicker`) filtered to kind
//!   `presentation`, and "Nová prezentácia" (a name, `POST
//!   /api/v1/presentations`).
//! - The items in order: a tap plays it OFF program (`POST
//!   /api/v1/playlists/{id}/play-video`, the existing route; #362
//!   ROZHODNUTÉ), ↑ / ↓ move it (`PUT …/order`), ✕ removes it. "Na program"
//!   cuts the program to the presentation (the shared `CutButton`, #379: red
//!   only while it is on program); from then a tap plays on the wall. "Zmazať
//!   prezentáciu" asks once more in the page, then deletes the playlist. An item not yet made (a YouTube video still downloading) reads
//!   "pripravuje sa" and does not play.
//! - "Pridať súbory": images, videos, MP3s (on a phone, the camera roll).
//!   Each file goes in 8 MiB parts (Cloudflare caps a body at 100 MB),
//!   with its progress; the server then makes the item in the background
//!   and lists it while it does ("spracúva sa") or why it failed.
//! - "Pridať YouTube": a link, imported like any video.
//! - The ONE shared Player (pause, seek, the badge) under the list.
//! - #376: in it, under the transport, the "Strih" row of the item in the Player, or of the one
//!   picked by its ⋯: its start, its end and its fade; a trimmed tile's
//!   length reads `✂` and the length that plays.
//!
//! - #415: a web page is an item too ("Webová stránka", only when the server
//!   has a page host; `components/presentation_web.rs`); its ⋯ "Otvoriť" opens
//!   it in the Player's preview to prepare it, the program does not change.
//!
//! The presentation is read again every 2 s while the page is open.

use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use sp_core::fit::Place;
use sp_core::presentation_trim::{Part, Trim, place_of_name, tile_length, tile_points};
use sp_core::presentation_view::{self, has_thumb, kind_badge, kind_sign, kind_sk, not_ready_sk};
use sp_core::ndi_item::NdiItem;
use sp_core::web_page::WebPage;
use wasm_bindgen::JsCast;

use crate::api;
use crate::components::player::Player;
use crate::components::playlist_picker::PlaylistPicker;
use crate::components::presentation_slideshow::PresentationSlideshow;
use crate::components::presentation_trim::{PresentationTrim, Save, TrimItem};
use crate::components::presentation_ndi::{EditedNdi, PresentationNdi};
use crate::components::presentation_web::{Edited, PresentationWeb};
use crate::components::program::{CutButton, Program};
use crate::components::selection;
use crate::components::share_inbox::ShareInbox;
use crate::components::task_queue::{ItemQueues, TAP_WAITS_MS};
use crate::components::uploads::Uploads;
use crate::store::DashboardStore;

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Item {
    id: i64,
    video_id: i64,
    kind: String,
    title: String,
    duration_ms: Option<u64>,
    ready: bool,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    fade_ms: u64,
    /// #392 gap 2: its own transition into it (absent / null = the
    /// presentation's).
    #[serde(default)]
    xfade_ms: Option<u64>,
    /// #392 gap 5: a video's end holds its last picture.
    #[serde(default)]
    end_hold: bool,
    /// #392 gap 3: how its pictures are placed (`fit` | `fill` | `stretch`;
    /// absent = the whole picture).
    #[serde(default)]
    fit: String,
    /// #415: a web page's settings.
    #[serde(default)]
    web_page: Option<WebPage>,
    /// #415: an NDI input's settings.
    #[serde(default)]
    ndi_input: Option<NdiItem>,
}

impl Item {
    fn trim(&self) -> Trim {
        Trim {
            start_ms: self.start_ms,
            end_ms: self.end_ms,
        }
    }

    /// What its tile is built from. Its points, its fade and a page's
    /// settings are not in it: a tile rebuilt by a save would lose the tap
    /// that came right after it.
    fn tile(&self) -> (i64, i64, String, String, Option<u64>, bool) {
        let (kind, title) = (self.kind.clone(), self.title.clone());
        (
            self.id,
            self.video_id,
            kind,
            title,
            self.duration_ms,
            self.ready,
        )
    }

    /// Its length; 0 for a still, or not known yet.
    fn length_ms(&self) -> u64 {
        let ms = self
            .duration_ms
            .filter(|_| !presentation_view::stands(&self.kind));
        ms.unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct ImportState {
    upload_id: String,
    name: String,
    state: String,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct View {
    name: String,
    items: Vec<Item>,
    imports: Vec<ImportState>,
    /// #378: its slideshow (absent from an older server = off).
    #[serde(default)]
    slideshow: Option<sp_core::presentation_slideshow::Slideshow>,
    /// #415: the server can show web pages (absent from an older one): only
    /// then the page offers to add one.
    #[serde(default)]
    web_host: bool,
}

#[derive(Deserialize)]
struct Created {
    id: i64,
}

#[component]
pub fn PresentationsPage() -> impl IntoView {
    let store = expect_context::<DashboardStore>();
    let view = RwSignal::new(None::<View>);
    // #377: the files being sent are the app's (they go on while another
    // page is open); this page shows its presentation's and adds to them.
    let uploads = expect_context::<Uploads>();
    let status = RwSignal::new(String::new());
    let new_name = RwSignal::new(String::new());
    let yt_url = RwSignal::new(String::new());

    let pid = Memo::new(move |_| {
        selection::selection_or_first_of_kind(
            &store.playlists.get(),
            store.selected_playlist.get(),
            "presentation",
        )
    });

    // Called from tasks that outlive the page (an upload ending after the
    // operator left): every read is a `try_*` (sp-ui-frontend.md), and the
    // view is set only when it changed, so the 2 s poll rebuilds no button
    // under a finger.
    // #372 review: the presentation being deleted. Between its DELETE and
    // the playlists answer it is still picked, and a read of it then is a
    // 404 (a console error): it is not read again.
    let deleting = StoredValue::new(None::<i64>);
    // #376: the saves of an item's points under way, and how many ended. A
    // read that overlaps one may carry the points from before it: not taken
    // (each save reads again once it ended).
    let saves = StoredValue::new((0_u32, 0_u32));
    let reload = move || {
        let Some(Some(id)) = pid.try_get_untracked() else {
            let _ = view.try_set(None);
            return;
        };
        if deleting.try_get_value() == Some(Some(id)) {
            return;
        }
        let before = saves.try_get_value();
        leptos::task::spawn_local(async move {
            if let Ok(v) = api::get::<View>(&format!("/api/v1/presentations/{id}")).await
                && before.is_some_and(|(under_way, _)| under_way == 0)
                && saves.try_get_value() == before
                && pid.try_get_untracked() == Some(Some(id))
                && view.try_get_untracked() != Some(Some(v.clone()))
            {
                let _ = view.try_set(Some(v));
            }
        });
    };
    // The tile last tapped or stepped to: one file twice is ONE video, two
    // tiles (`presentation_view::current_item`).
    let last_item = RwSignal::new(None::<i64>);
    // #376: the tile whose points were asked for by its ⋯ (a tap ends it).
    let trim_pick = RwSignal::new(None::<i64>);
    // #415: the web page being added or edited.
    let web_edit = RwSignal::new(None::<Edited>);
    let web_open = RwSignal::new(None::<i64>);
    // #415: the NDI input being added or edited.
    let ndi_edit = RwSignal::new(None::<EditedNdi>);
    // Another presentation picked: its tiles wait for its own view, so no
    // tile of the old one asks the new one for a thumbnail or plays.
    Effect::new(move |prev: Option<Option<i64>>| {
        let now = pid.get();
        if prev.is_some_and(|p| p != now) {
            view.set(None);
            last_item.set(None);
            trim_pick.set(None);
            web_edit.set(None);
            ndi_edit.set(None);
            web_open.set(None);
        }
        reload();
        now
    });
    let alive = RwSignal::new(true);
    on_cleanup(move || alive.set(false));
    leptos::task::spawn_local(async move {
        while alive.try_get_untracked() == Some(true) {
            gloo_timers::future::TimeoutFuture::new(2_000).await;
            if alive.try_get_untracked() == Some(true) {
                reload();
            }
        }
    });

    let create = move |_| {
        let name = new_name.get_untracked().trim().to_string();
        if name.is_empty() {
            status.set("Zadaj názov prezentácie.".to_string());
            return;
        }
        leptos::task::spawn_local(async move {
            #[derive(Serialize)]
            struct Body {
                name: String,
            }
            match api::post_json::<_, Created>("/api/v1/presentations", &Body { name }).await {
                Ok(c) => {
                    store.load_playlists().await;
                    store.selected_playlist.set(Some(c.id));
                    new_name.set(String::new());
                    status.set("Prezentácia vytvorená.".to_string());
                }
                Err(e) => status.set(format!("Vytvorenie zlyhalo: {e}")),
            }
        });
    };

    // #372: the files go one after another, in the order picked or shared,
    // through the app's ONE queue (#377: `components/uploads.rs`). A file
    // sent whole becomes an item: read the view again at once.
    let send_files = move |id: i64, files: Vec<web_sys::File>| uploads.send(id, files);
    Effect::new(move |prev: Option<u64>| {
        let now = uploads.landed();
        if prev.is_some_and(|p| p != now) {
            reload();
        }
        now
    });

    let on_files = move |ev: leptos::ev::Event| {
        let Some(id) = pid.get_untracked() else {
            return;
        };
        let Some(input) = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
        else {
            return;
        };
        let Some(list) = input.files() else { return };
        let files: Vec<web_sys::File> = (0..list.length()).filter_map(|i| list.get(i)).collect();
        input.set_value("");
        send_files(id, files);
    };
    // #362: files a share left (Android "Zdieľať → SongPlayer") go the same way.
    let on_shared = Callback::new(move |files: Vec<web_sys::File>| {
        if let Some(id) = pid.get_untracked() {
            send_files(id, files);
        }
    });
    let add_yt = move |_| {
        let Some(id) = pid.get_untracked() else {
            return;
        };
        let url = yt_url.get_untracked().trim().to_string();
        if url.is_empty() {
            return;
        }
        status.set("Pridávam YouTube video…".to_string());
        leptos::task::spawn_local(async move {
            #[derive(Serialize)]
            struct Body {
                url: String,
            }
            #[derive(Deserialize)]
            struct Added {}
            let path = format!("/api/v1/presentations/{id}/youtube");
            match api::post_json::<_, Added>(&path, &Body { url }).await {
                Ok(_) => {
                    yt_url.set(String::new());
                    status.set("YouTube video pridané, sťahuje sa.".to_string());
                    reload();
                }
                Err(e) => status.set(format!("Pridanie zlyhalo: {e}")),
            }
        });
    };

    // A tap right after a change plays with it.
    let queues = ItemQueues::new();
    let save = Callback::new(move |change: Save| {
        saves.update_value(|s| s.0 += 1);
        queues.run(change.item, async move {
            let Save {
                path, body, failed, ..
            } = change;
            let saved = api::put_json_empty_within(&path, &body, TAP_WAITS_MS).await;
            let _ = saves.try_update_value(|s| *s = (s.0 - 1, s.1.wrapping_add(1)));
            if let Err(why) = saved {
                failed.run(why);
            }
            reload();
        });
    });
    let play = move |item: i64, video_id: i64| {
        let Some(id) = pid.get_untracked() else {
            return;
        };
        last_item.set(Some(item));
        trim_pick.set(None);
        queues.tap(item, move |overtaken| async move {
            #[derive(Serialize)]
            struct Body {
                video_id: i64,
                item_id: i64,
            }
            let path = format!("/api/v1/playlists/{id}/play-video");
            let body = Body {
                video_id,
                item_id: item,
            };
            let sent = api::post_json_empty_until(&path, &body, Some(&overtaken)).await;
            if let Err(e) = sent.or_else(|e| overtaken.aborted().then_some(()).ok_or(e)) {
                let _ = status.try_set(format!("Prehranie zlyhalo: {e}"));
            }
        });
    };

    let move_item = move |item: i64, up: bool| {
        let Some(id) = pid.get_untracked() else {
            return;
        };
        let Some(v) = view.get_untracked() else {
            return;
        };
        let mut order: Vec<i64> = v.items.iter().map(|i| i.id).collect();
        let Some(index) = order.iter().position(|x| *x == item) else {
            return;
        };
        let other = if up {
            index.checked_sub(1)
        } else {
            Some(index + 1)
        };
        let Some(other) = other.filter(|o| *o < order.len()) else {
            return;
        };
        order.swap(index, other);
        leptos::task::spawn_local(async move {
            #[derive(Serialize)]
            struct Body {
                items: Vec<i64>,
            }
            let path = format!("/api/v1/presentations/{id}/order");
            if let Err(e) = api::put_json_empty(&path, &Body { items: order }).await {
                status.set(format!("Presun zlyhal: {e}"));
            }
            reload();
        });
    };

    // Deleting asks once more in the page (no browser dialog); the question
    // is forgotten on another presentation and after 5 s.
    let confirm_delete = RwSignal::new(false);
    // Only the newest question's timer may forget it.
    let confirm_gen = StoredValue::new(0_u32);
    Effect::new(move |_| {
        pid.track();
        confirm_delete.set(false);
    });
    let delete_presentation = move |_| {
        let Some(id) = pid.get_untracked() else {
            return;
        };
        if !confirm_delete.get_untracked() {
            confirm_delete.set(true);
            let asked = confirm_gen.get_value().wrapping_add(1);
            confirm_gen.set_value(asked);
            leptos::task::spawn_local(async move {
                gloo_timers::future::TimeoutFuture::new(5_000).await;
                if confirm_gen.try_get_value() == Some(asked) {
                    let _ = confirm_delete.try_set(false);
                }
            });
            return;
        }
        confirm_delete.set(false);
        deleting.set_value(Some(id));
        leptos::task::spawn_local(async move {
            match api::delete(&format!("/api/v1/playlists/{id}")).await {
                Ok(()) => {
                    // #377: its files still to be sent go with it.
                    uploads.forget(id);
                    store.load_playlists().await;
                    let _ = status.try_set("Prezentácia zmazaná.".to_string());
                }
                Err(e) => {
                    let _ = deleting.try_set_value(None);
                    let _ = status.try_set(format!("Zmazanie zlyhalo: {e}"));
                }
            }
        });
    };

    let remove = move |item: i64| {
        let Some(id) = pid.get_untracked() else {
            return;
        };
        leptos::task::spawn_local(async move {
            let path = format!("/api/v1/presentations/{id}/items/{item}");
            if let Err(e) = api::delete(&path).await {
                status.set(format!("Odstránenie zlyhalo: {e}"));
            }
            reload();
        });
    };

    // A tile dragged onto another takes its place (desktop); the tile's ⋯
    // moves it one step (a phone has no drag and drop).
    let dragged = RwSignal::new(None::<i64>);
    let move_to = move |from_item: i64, to_item: i64| {
        let Some(id) = pid.get_untracked() else {
            return;
        };
        let Some(v) = view.get_untracked() else {
            return;
        };
        let mut order: Vec<i64> = v.items.iter().map(|i| i.id).collect();
        let (Some(from), Some(to)) = (
            order.iter().position(|x| *x == from_item),
            order.iter().position(|x| *x == to_item),
        ) else {
            return;
        };
        if from == to {
            return;
        }
        let moved = order.remove(from);
        order.insert(to, moved);
        leptos::task::spawn_local(async move {
            #[derive(Serialize)]
            struct Body {
                items: Vec<i64>,
            }
            let path = format!("/api/v1/presentations/{id}/order");
            if let Err(e) = api::put_json_empty(&path, &Body { items: order }).await {
                let _ = status.try_set(format!("Presun zlyhal: {e}"));
            }
            reload();
        });
    };

    // Renaming a tile in place: the item being edited and its text.
    let editing = RwSignal::new(None::<i64>);
    let edit_text = RwSignal::new(String::new());
    let save_title = move |item: i64| {
        let Some(id) = pid.get_untracked() else {
            return;
        };
        // Enter saves and removes the field, whose blur then asks again:
        // only the edit still open is saved.
        if editing.get_untracked() != Some(item) {
            return;
        }
        let title = edit_text.get_untracked().trim().to_string();
        editing.set(None);
        if title.is_empty() {
            return;
        }
        leptos::task::spawn_local(async move {
            #[derive(Serialize)]
            struct Body {
                title: String,
            }
            let path = format!("/api/v1/presentations/{id}/items/{item}");
            if let Err(e) = api::patch_json_empty(&path, &Body { title }).await {
                let _ = status.try_set(format!("Premenovanie zlyhalo: {e}"));
            }
            reload();
        });
    };

    // The tile whose ⋯ menu is open, and the page's own ⋯ menu.
    let menu = RwSignal::new(None::<i64>);
    let page_menu = RwSignal::new(false);

    // What this presentation plays (`presentation_view::Now`, the Player
    // badge's own WS state) and which tile it is. Memos: a position tick
    // touches no tile.
    let playing = Memo::new(move |_| {
        use sp_core::playback::{PlaybackState, TransportState};
        let id = pid.get()?;
        let np = store.now_playing.get().get(&id).cloned()?;
        sp_core::presentation_view::now_of(
            np.state_known,
            np.video_id,
            np.transport == TransportState::Playing || np.state == PlaybackState::Playing,
            np.transport == TransportState::Paused,
            np.state == PlaybackState::Playing,
        )
    });
    let pairs = move |ready_only: bool| -> Vec<(i64, i64)> {
        view.with(|v| {
            v.as_ref()
                .map(|v| {
                    v.items
                        .iter()
                        .filter(|i| !ready_only || i.ready)
                        .map(|i| (i.id, i.video_id))
                        .collect()
                })
                .unwrap_or_default()
        })
    };
    let current = Memo::new(move |_| {
        let video = playing.get().map(|(v, _)| v);
        sp_core::presentation_view::current_item(&pairs(false), video, last_item.get())
    });
    // #379: on program = the program's source is this presentation, also
    // while it is paused or plays nothing.
    let program = expect_context::<Program>();
    let on_air = Memo::new(move |_| pid.get().is_some() && program.source.get() == pid.get());
    let still = Memo::new(move |_| {
        let Some(item) = current.get() else {
            return false;
        };
        view.with(|v| {
            v.as_ref().is_some_and(|v| {
                v.items
                    .iter()
                    .any(|i| i.id == item && presentation_view::stands(&i.kind))
            })
        })
    });
    // #376: whose points the "Strih" row shows: the tile picked by its ⋯, else
    // the one in the Player, else the one played last (its end empties the
    // Player). Of one file's two tiles the one tapped in ANOTHER tab is not
    // known here: then none, until one is picked. "Tu" is the Player's
    // position, so only for a tile of the file in it.
    let trim_item = Memo::new(move |_| {
        let presentation = pid.get()?;
        let playing = playing.get().map(|(v, _)| v);
        let all = pairs(false);
        let picked = trim_pick.get().filter(|p| all.iter().any(|i| i.0 == *p));
        let id = picked.or_else(|| match playing {
            Some(_) => presentation_view::sure_item(&all, playing, last_item.get()),
            None => last_item.get(),
        })?;
        view.with(|v| {
            let v = v.as_ref()?;
            let item = v.items.iter().find(|i| i.id == id && i.ready)?;
            // #392 gap 2: a photo's row too (its transition only).
            Some(TrimItem {
                presentation,
                id,
                title: item.title.clone(),
                length_ms: item.length_ms(),
                part: Part {
                    trim: item.trim(),
                    fade_ms: item.fade_ms,
                    still: false,
                    item: None,
                    xfade_ms: 0,
                    hold_end: item.end_hold,
                    place: place_of_name(&item.fit).unwrap_or(Place::Fit),
                },
                xfade: item.xfade_ms,
                presentation_xfade_ms: v.slideshow.unwrap_or_default().crossfade_ms(),
                sound: item.kind == "audio",
            })
        })
    });
    let shown_ms = RwSignal::new(0_u64);
    let here = Signal::derive(move || {
        let (video, id) = (playing.get()?.0, trim_item.get()?.id);
        pairs(false).contains(&(id, video)).then(|| shown_ms.get())
    });
    // #380: "Na začiatok" = the start point of the item in the Player.
    let start_ms = Signal::derive(move || {
        let playing = playing.get().map(|(v, _)| v);
        let item = presentation_view::sure_item(&pairs(false), playing, last_item.get());
        view.with(|v| {
            let items = v.as_ref().map(|v| v.items.as_slice()).unwrap_or_default();
            let item = items.iter().find(|i| Some(i.id) == item);
            item.and_then(|i| i.start_ms).unwrap_or(0)
        })
    });
    let edit_web = move |item: i64| {
        menu.set(None);
        let page = view.with_untracked(|v| {
            let item = v.as_ref()?.items.iter().find(|i| i.id == item)?;
            item.web_page.clone()
        });
        web_edit.set(page.map(|page| Edited::Item(item, page)));
    };
    let edit_ndi = move |item: i64| {
        menu.set(None);
        let input = view.with_untracked(|v| {
            let item = v.as_ref()?.items.iter().find(|i| i.id == item)?;
            item.ndi_input.clone()
        });
        ndi_edit.set(input.map(|input| EditedNdi::Item(item, input)));
    };
    let pick_trim = move |item: i64| {
        menu.set(None);
        trim_pick.set(Some(item));
        // On a phone the row lies under every tile.
        request_animation_frame(|| {
            if let Ok(Some(row)) = document().query_selector(".pres-trim") {
                row.scroll_into_view();
            }
        });
    };
    // ⏮ / ⏭ of the presentation: the tile before / after the current one.
    let step = move |forward: bool| {
        let ready = view.with_untracked(|v| {
            v.as_ref()
                .map(|v| {
                    v.items
                        .iter()
                        .filter(|i| i.ready)
                        .map(|i| (i.id, i.video_id))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        });
        if let Some((item, video)) =
            sp_core::presentation_view::step_target(&ready, current.get_untracked(), forward)
        {
            play(item, video);
        }
    };

    let web_host = Memo::new(move |_| view.with(|v| v.as_ref().is_some_and(|v| v.web_host)));

    view! {
        <div class="pres-page presentations-page" data-testid="presentations-page">
            <aside class="pres-side">
                <h2 class="pres-h">"Prezentácie"</h2>
                <form
                    class="pres-new"
                    on:submit=move |ev| {
                        ev.prevent_default();
                        create(());
                    }
                >
                    <input
                        class="pres-input"
                        type="text"
                        placeholder="Nová prezentácia…"
                        data-testid="presentation-new-name"
                        prop:value=move || new_name.get()
                        on:input=move |ev| new_name.set(event_target_value(&ev))
                    />
                    <button
                        type="button"
                        class="pres-btn pres-btn-primary"
                        data-testid="presentation-create"
                        title="Nová prezentácia"
                        on:click=move |_| create(())
                    >
                        "+ Nová"
                    </button>
                </form>
                <PlaylistPicker kinds=vec!["presentation".to_string()] />
            </aside>
            <section class="pres-main">
                <span class="pres-status" data-testid="presentation-status">
                    {move || status.get()}
                </span>
                <ShareInbox
                    target=Signal::derive(move || pid.get().and(view.get().map(|v| v.name)))
                    on_add=on_shared
                />
                {move || match pid.get() {
                    None => view! {
                        <p class="pres-none" data-testid="presentation-none">
                            "Zatiaľ žiadna prezentácia — vytvor si ju vľavo."
                        </p>
                    }.into_any(),
                    Some(id) => view! {
                        <>
                            <div class="pres-head">
                                <h1 class="pres-title">
                                    {move || view.get().map(|v| v.name).unwrap_or_default()}
                                </h1>
                                // #362 ROZHODNUTÉ: a tap plays off program; this
                                // cuts the program to the presentation.
                                <CutButton
                                    source=id
                                    testid="presentation-to-program"
                                    class="cut-main pres-btn-air"
                                    title="Prepne program (stenu a zvuk do sály) na túto prezentáciu"
                                >
                                    {move || if on_air.get() { "● Na programe" } else { "Na program" }}
                                </CutButton>
                                <div class="pres-menu-wrap">
                                    <button
                                        class="pres-btn pres-btn-ghost"
                                        data-testid="presentation-menu"
                                        title="Ďalšie"
                                        on:click=move |_| page_menu.update(|m| *m = !*m)
                                    >
                                        "⋯"
                                    </button>
                                    <div class="pres-menu" class:open=move || page_menu.get()>
                                        <button
                                            class="pres-menu-item danger"
                                            data-testid="presentation-delete"
                                            on:click=delete_presentation
                                        >
                                            {move || if confirm_delete.get() { "Naozaj zmazať?" } else { "Zmazať prezentáciu" }}
                                        </button>
                                    </div>
                                </div>
                            </div>
                            <ol class="pres-grid" data-testid="presentation-items">
                                <For
                                    each=move || view.get().map(|v| v.items).unwrap_or_default()
                                    key=Item::tile
                                    children=move |item| {

                                        let video_id = item.video_id;
                                        let item_id = item.id;
                                        let ready = item.ready;
                                        let kind = item.kind.clone();
                                        let is_web = kind == presentation_view::WEB;
                                        let is_ndi = kind == presentation_view::NDI;
                                        let not_ready = not_ready_sk(&kind);
                                        let title = item.title.clone();
                                        let thumb = (ready && has_thumb(&kind))
                                            .then(|| sp_core::presentation_view::thumb_url(id, item_id, video_id));
                                        let thumb_failed = RwSignal::new(false);
                                        let length_ms = item.length_ms();
                                        let has_points = ready && length_ms > 0;
                                        let points = Memo::new(move |_| view.with(|v| {
                                            let items = v.as_ref().map(|v| v.items.as_slice()).unwrap_or_default();
                                            items.iter().find(|i| i.id == item_id).map(Item::trim).unwrap_or_default()
                                        }));
                                        let hover = {
                                            let what = format!("{title} — {}", kind_sk(&kind));
                                            move || match tile_points(points.get(), length_ms) {
                                                Some(part) => format!("{what}, {part}"),
                                                None => what.clone(),
                                            }
                                        };
                                        let state = move || {
                                            (current.get() == Some(item_id))
                                                .then(|| playing.get().map(|(_, now)| now))
                                                .flatten()
                                        };
                                        view! {
                                            <li
                                                class="pres-tile presentation-item"
                                                class:live=move || state() == Some(sp_core::presentation_view::Now::Plays)
                                                class:air=move || state() == Some(sp_core::presentation_view::Now::Air)
                                                class:pending=!ready
                                                class:drop-target=move || dragged.get().is_some_and(|d| d != item_id)
                                                data-testid="presentation-item"
                                                data-kind=kind.clone()
                                                draggable="true"
                                                on:dragstart=move |_| dragged.set(Some(item_id))
                                                on:dragend=move |_| dragged.set(None)
                                                on:dragover=move |ev| ev.prevent_default()
                                                on:drop=move |ev| {
                                                    ev.prevent_default();
                                                    if let Some(from) = dragged.get_untracked() {
                                                        dragged.set(None);
                                                        move_to(from, item_id);
                                                    }
                                                }
                                            >
                                                <button
                                                    class="pres-thumb presentation-item-play"
                                                    data-testid="presentation-item-play"
                                                    title=hover
                                                    disabled=!ready
                                                    on:click=move |_| play(item_id, video_id)
                                                >
                                                    {match thumb {
                                                        Some(src) => view! {
                                                            <img
                                                                class="pres-thumb-img"
                                                                class:player-hidden=move || thumb_failed.get()
                                                                src=src
                                                                alt=""
                                                                loading="lazy"
                                                                on:error=move |_| thumb_failed.set(true)
                                                            />
                                                        }.into_any(),
                                                        None => view! { <span></span> }.into_any(),
                                                    }}
                                                    <span class="pres-sign">{kind_sign(&kind)}</span>
                                                    <span class="pres-kind">{kind_badge(&kind)}</span>
                                                    {(!ready || has_points).then(|| view! {
                                                        <span class="pres-len">
                                                            {move || if ready { tile_length(points.get(), length_ms) } else { not_ready.to_string() }}
                                                        </span>
                                                    })}
                                                    <span class="pres-now">
                                                        {move || match state() {
                                                            Some(sp_core::presentation_view::Now::Air) => "NA PROGRAME",
                                                            Some(sp_core::presentation_view::Now::Plays) => "HRÁ",
                                                            Some(sp_core::presentation_view::Now::Paused) => "POZASTAVENÉ",
                                                            None => "",
                                                        }}
                                                    </span>
                                                </button>
                                                <div class="pres-cap">
                                                    {move || if editing.get() == Some(item_id) {
                                                        view! {
                                                            <input
                                                                class="pres-input pres-rename"
                                                                data-testid="presentation-item-rename"
                                                                prop:value=move || edit_text.get()
                                                                on:input=move |ev| edit_text.set(event_target_value(&ev))
                                                                on:keydown=move |ev| match ev.key().as_str() {
                                                                    "Enter" => save_title(item_id),
                                                                    "Escape" => editing.set(None),
                                                                    _ => {}
                                                                }
                                                                on:blur=move |_| save_title(item_id)
                                                            />
                                                        }.into_any()
                                                    } else {
                                                        let shown = title.clone();
                                                        let start = title.clone();
                                                        view! {
                                                            <button
                                                                class="pres-name"
                                                                data-testid="presentation-item-title"
                                                                title="Premenovať"
                                                                on:click=move |_| {
                                                                    edit_text.set(start.clone());
                                                                    editing.set(Some(item_id));
                                                                }
                                                            >
                                                                {shown}
                                                            </button>
                                                        }.into_any()
                                                    }}
                                                    <div class="pres-menu-wrap">
                                                        <button
                                                            class="pres-dots"
                                                            data-testid="presentation-item-menu"
                                                            title="Ďalšie"
                                                            on:click=move |_| menu.update(|m| {
                                                                *m = if *m == Some(item_id) { None } else { Some(item_id) }
                                                            })
                                                        >
                                                            "⋯"
                                                        </button>
                                                        <div class="pres-menu" class:open=move || menu.get() == Some(item_id)>
                                                            <button class="pres-menu-item" data-testid="presentation-item-up"
                                                                on:click=move |_| { menu.set(None); move_item(item_id, true) }>"← Skôr"</button>
                                                            <button class="pres-menu-item" data-testid="presentation-item-down"
                                                                on:click=move |_| { menu.set(None); move_item(item_id, false) }>"Neskôr →"</button>
                                                            {has_points.then(|| view! {
                                                                <button class="pres-menu-item" data-testid="presentation-item-trim"
                                                                    on:click=move |_| pick_trim(item_id)>"Strih a prechod"</button>
                                                            })}
                                                            {(ready && !has_points).then(|| view! {
                                                                <button class="pres-menu-item" data-testid="presentation-item-transition"
                                                                    on:click=move |_| pick_trim(item_id)>"Prechod"</button>
                                                            })}
                                                            {(is_web && ready).then(|| view! {
                                                                <button class="pres-menu-item" data-testid="presentation-item-open"
                                                                    on:click=move |_| { menu.set(None); web_open.set(Some(item_id)) }>"Otvoriť"</button>
                                                            })}
                                                            {is_web.then(|| view! {
                                                                <button class="pres-menu-item" data-testid="presentation-item-web"
                                                                    on:click=move |_| edit_web(item_id)>"Upraviť stránku"</button>
                                                            })}
                                                            {is_ndi.then(|| view! {
                                                                <button class="pres-menu-item" data-testid="presentation-item-ndi"
                                                                    on:click=move |_| edit_ndi(item_id)>"Upraviť vstup"</button>
                                                            })}
                                                            <button class="pres-menu-item danger" data-testid="presentation-item-remove"
                                                                on:click=move |_| { menu.set(None); remove(item_id) }>"Odstrániť"</button>
                                                        </div>
                                                    </div>
                                                </div>
                                            </li>
                                        }
                                    }
                                />
                                {move || view.get().map(|v| v.imports).unwrap_or_default().into_iter().map(|imp| {
                                    let (text, failed) = match (imp.error, imp.state.as_str()) {
                                        (Some(e), _) => (format!("nepodarilo sa: {e}"), true),
                                        (None, "waiting") => ("čaká, kým dobehne iné spracovanie…".to_string(), false),
                                        (None, _) => ("spracúva sa…".to_string(), false),
                                    };
                                    view! {
                                        <li class="pres-tile pres-work" class:failed=failed
                                            data-testid="presentation-import" data-state=imp.state.clone() data-upload=imp.upload_id.clone()>
                                            <div class="pres-thumb"><span class="pres-work-text">{text}</span></div>
                                            <div class="pres-cap"><span class="pres-name static">{imp.name.clone()}</span></div>
                                        </li>
                                    }
                                }).collect_view()}
                                // #377: keyed on the file and its state, so a
                                // progress tick changes text, never a tile.
                                <For
                                    each=move || uploads.of(id)
                                    key=|s| (s.key, s.sending, s.error.is_some())
                                    children=move |s| {
                                        let key = s.key;
                                        let failed = s.error.is_some();
                                        let state = if failed { "failed" } else if s.sending { "sending" } else { "waiting" };
                                        let tile = move || uploads.tile(key).unwrap_or_default();
                                        view! {
                                            <li class="pres-tile pres-work" class:failed=failed data-testid="presentation-sending" data-state=state>
                                                <div class="pres-thumb">
                                                    <span class="pres-work-text">{move || tile().0}</span>
                                                    <span class="pres-bar"><i style=move || format!("width:{}%", tile().1)></i></span>
                                                </div>
                                                <div class="pres-cap">
                                                    <span class="pres-name static">{s.name.clone()}</span>
                                                    {failed.then(|| view! {
                                                        <button class="pres-btn pres-dismiss" data-testid="presentation-sending-dismiss"
                                                            title="Zavrieť" on:click=move |_| uploads.dismiss(key)>"✕"</button>
                                                    })}
                                                </div>
                                            </li>
                                        }
                                    }
                                />
                                <li class="pres-add">
                                    <span class="pres-add-plus">"＋"</span>
                                    <label class="pres-btn presentation-files">
                                        "Pridať súbory"
                                        <input
                                            type="file"
                                            multiple=true
                                            accept="image/*,video/*,audio/*"
                                            data-testid="presentation-files"
                                            on:change=on_files
                                        />
                                    </label>
                                    <span class="pres-add-hint">"obrázky, videá, MP3"</span>
                                    <div class="pres-yt">
                                        <input
                                            class="pres-input"
                                            type="url"
                                            placeholder="YouTube odkaz"
                                            data-testid="presentation-youtube-url"
                                            prop:value=move || yt_url.get()
                                            on:input=move |ev| yt_url.set(event_target_value(&ev))
                                        />
                                        <button class="pres-btn" data-testid="presentation-youtube-add" on:click=add_yt>
                                            "Pridať"
                                        </button>
                                    </div>
                                    // #415: only where the server can show one.
                                    {move || web_host.get().then(|| view! {
                                        <button class="pres-btn" data-testid="presentation-web-add"
                                            on:click=move |_| web_edit.set(Some(Edited::New))>
                                            "Webová stránka"
                                        </button>
                                    })}
                                    <button class="pres-btn" data-testid="presentation-ndi-add"
                                        on:click=move |_| ndi_edit.set(Some(EditedNdi::New))>
                                        "Počítač cez NDI"
                                    </button>
                                </li>
                            </ol>
                            <PresentationWeb presentation=id edited=web_edit on_saved=Callback::new(move |()| reload()) />
                            <PresentationNdi presentation=id edited=ndi_edit on_saved=Callback::new(move |()| reload()) />
                            // #378: under the tiles (a phone sees the tiles first).
                            <PresentationSlideshow
                                presentation=id
                                stored=Memo::new(move |_| view.with(|v| v.as_ref().and_then(|v| v.slideshow)))
                            />
                            <div class="pres-player">
                                <div class="pres-step">
                                    <button class="pres-btn" data-testid="presentation-prev" title="Predošlá položka"
                                        on:click=move |_| step(false)>"⏮ Predošlá"</button>
                                    <button class="pres-btn" data-testid="presentation-next" title="Ďalšia položka"
                                        on:click=move |_| step(true)>"Ďalšia ⏭"</button>
                                </div>
                                <Player playlist_id=id presentation=Signal::derive(move || still.get()) shown_ms=shown_ms start_ms=start_ms opened=web_open>
                                    <PresentationTrim item=trim_item here=here save=save />
                                </Player>
                            </div>
                        </>
                    }.into_any(),
                }}
            </section>
        </div>
    }
}
