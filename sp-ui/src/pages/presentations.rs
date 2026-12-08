//! #362: `/prezentacie` — prepare a presentation and play it by a click.
//!
//! - The ONE playlist chooser (`PlaylistPicker`) filtered to kind
//!   `presentation`, and "Nová prezentácia" (a name, `POST
//!   /api/v1/presentations`).
//! - The items in order: a tap plays it OFF program (`POST
//!   /api/v1/playlists/{id}/play-video`, the existing route; #362
//!   ROZHODNUTÉ), ↑ / ↓ move it (`PUT …/order`), ✕ removes it. "Na program"
//!   cuts the program to the presentation (`POST /api/v1/program/cut`, the
//!   program control's route); from then a tap plays on the wall. "Zmazať
//!   prezentáciu" asks once more in the page, then deletes the playlist. An item not yet made (a YouTube video still downloading) reads
//!   "pripravuje sa" and does not play.
//! - "Pridať súbory": images, videos, MP3s (on a phone, the camera roll).
//!   Each file goes in 8 MiB parts (Cloudflare caps a body at 100 MB),
//!   with its progress; the server then makes the item in the background
//!   and lists it while it does ("spracúva sa") or why it failed.
//! - "Pridať YouTube": a link, imported like any video.
//! - The ONE shared Player (pause, seek, the badge) under the list.
//!
//! The presentation is read again every 2 s while the page is open.

use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsCast;

use crate::api;
use crate::components::player::Player;
use crate::components::playlist_picker::PlaylistPicker;
use crate::components::selection;
use crate::store::DashboardStore;

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Item {
    id: i64,
    video_id: i64,
    kind: String,
    title: String,
    duration_ms: Option<i64>,
    ready: bool,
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
    items: Vec<Item>,
    imports: Vec<ImportState>,
}

#[derive(Deserialize)]
struct Created {
    id: i64,
}

#[derive(Deserialize)]
struct Started {
    upload_id: String,
    chunk_size: f64,
}

/// One file being sent: its name and how much went.
#[derive(Debug, Clone, PartialEq)]
struct Sending {
    key: u64,
    name: String,
    percent: u32,
    error: Option<String>,
}

fn kind_sk(kind: &str) -> &'static str {
    match kind {
        "image" => "obrázok",
        "video" => "video",
        "audio" => "zvuk",
        "youtube" => "YouTube",
        _ => "",
    }
}

fn length_sk(ms: Option<i64>, kind: &str) -> String {
    if kind == "image" {
        return "drží do ďalšieho kliku".to_string();
    }
    match ms {
        Some(ms) if ms > 0 => format!("{}:{:02}", ms / 60_000, (ms / 1000) % 60),
        _ => String::new(),
    }
}

/// Send `file` to presentation `id` in parts; `progress` gets 0..=100.
async fn send_file(id: i64, file: web_sys::File, progress: impl Fn(u32)) -> Result<(), String> {
    #[derive(Serialize)]
    struct Start {
        name: String,
        // The server reads a u64: an f64 is sent as `68.0` and refused (400).
        size: u64,
    }
    let size = file.size();
    let started: Started = api::post_json(
        &format!("/api/v1/presentations/{id}/uploads"),
        &Start {
            name: file.name(),
            size: size as u64,
        },
    )
    .await?;
    let chunk = started.chunk_size;
    let parts = (size / chunk).ceil().max(1.0) as u64;
    for n in 0..parts {
        let start = n as f64 * chunk;
        let end = (start + chunk).min(size);
        let blob = file
            .slice_with_f64_and_f64(start, end)
            .map_err(|_| "súbor sa nedá prečítať".to_string())?;
        let url = format!(
            "/api/v1/presentations/{id}/uploads/{}/{n}",
            started.upload_id
        );
        let resp = gloo_net::http::Request::put(&url)
            .body(blob)
            .map_err(|e| e.to_string())?
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.ok() {
            return Err(format!("časť {} → {}", n + 1, resp.status()));
        }
        progress(((n + 1) * 100 / parts) as u32);
    }
    #[derive(Serialize)]
    struct Done {}
    let url = format!(
        "/api/v1/presentations/{id}/uploads/{}/done",
        started.upload_id
    );
    let resp = gloo_net::http::Request::post(&url)
        .json(&Done {})
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status() != 202 {
        return Err(resp
            .text()
            .await
            .unwrap_or_else(|_| resp.status().to_string()));
    }
    Ok(())
}

#[component]
pub fn PresentationsPage() -> impl IntoView {
    let store = expect_context::<DashboardStore>();
    let view = RwSignal::new(None::<View>);
    let sending = RwSignal::new(Vec::<Sending>::new());
    let next_key = StoredValue::new(0_u64);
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
    let reload = move || {
        let Some(Some(id)) = pid.try_get_untracked() else {
            let _ = view.try_set(None);
            return;
        };
        leptos::task::spawn_local(async move {
            if let Ok(v) = api::get::<View>(&format!("/api/v1/presentations/{id}")).await
                && pid.try_get_untracked() == Some(Some(id))
                && view.try_get_untracked() != Some(Some(v.clone()))
            {
                let _ = view.try_set(Some(v));
            }
        });
    };
    Effect::new(move |_| {
        pid.track();
        reload();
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
                    if let Ok(all) =
                        api::get::<Vec<sp_core::models::Playlist>>("/api/v1/playlists").await
                    {
                        store.playlists.set(all);
                    }
                    store.selected_playlist.set(Some(c.id));
                    new_name.set(String::new());
                    status.set("Prezentácia vytvorená.".to_string());
                }
                Err(e) => status.set(format!("Vytvorenie zlyhalo: {e}")),
            }
        });
    };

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
        for file in files {
            let key = next_key.get_value();
            next_key.set_value(key + 1);
            sending.update(|s| {
                s.push(Sending {
                    key,
                    name: file.name(),
                    percent: 0,
                    error: None,
                })
            });
            leptos::task::spawn_local(async move {
                let set = move |f: &dyn Fn(&mut Sending)| {
                    let _ = sending.try_update(|s| {
                        if let Some(x) = s.iter_mut().find(|x| x.key == key) {
                            f(x);
                        }
                    });
                };
                let sent = send_file(id, file, |p| set(&|x| x.percent = p)).await;
                match sent {
                    Ok(()) => {
                        let _ = sending.try_update(|s| s.retain(|x| x.key != key));
                        reload();
                    }
                    Err(e) => set(&|x| x.error = Some(e.clone())),
                }
            });
        }
    };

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

    let play = move |video_id: i64| {
        let Some(id) = pid.get_untracked() else {
            return;
        };
        leptos::task::spawn_local(async move {
            #[derive(Serialize)]
            struct Body {
                video_id: i64,
            }
            let path = format!("/api/v1/playlists/{id}/play-video");
            if let Err(e) = api::post_json_empty(&path, &Body { video_id }).await {
                status.set(format!("Prehranie zlyhalo: {e}"));
            }
        });
    };

    let move_item = move |index: usize, up: bool| {
        let Some(id) = pid.get_untracked() else {
            return;
        };
        let Some(v) = view.get_untracked() else {
            return;
        };
        let mut order: Vec<i64> = v.items.iter().map(|i| i.id).collect();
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

    // #362 ROZHODNUTÉ: a tap plays off program; this cuts the program to the
    // presentation (the program control's own cut route).
    let to_program = move |_| {
        let Some(id) = pid.get_untracked() else {
            return;
        };
        leptos::task::spawn_local(async move {
            #[derive(Serialize)]
            struct Body {
                source: i64,
            }
            let path = "/api/v1/program/cut";
            let body = Body { source: id };
            let cut = api::post_json_status::<_, serde::de::IgnoredAny>(path, &body);
            let text = match cut.await {
                Ok(_) => "Prezentácia je na programe.".to_string(),
                Err((409, answer)) => {
                    let reason = serde_json::from_str::<
                        crate::components::program_control::CutRefused,
                    >(&answer)
                    .map(|r| r.reason)
                    .unwrap_or_default();
                    format!(
                        "Prepnutie odmietnuté: {}",
                        sp_core::program_refusal::refusal_text(&reason)
                    )
                }
                Err(e) => format!("Prepnutie zlyhalo: {}", api::post_error(path, e)),
            };
            let _ = status.try_set(text);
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
        leptos::task::spawn_local(async move {
            match api::delete(&format!("/api/v1/playlists/{id}")).await {
                Ok(()) => {
                    if let Ok(all) =
                        api::get::<Vec<sp_core::models::Playlist>>("/api/v1/playlists").await
                    {
                        let _ = store.playlists.try_set(all);
                    }
                    let _ = status.try_set("Prezentácia zmazaná.".to_string());
                }
                Err(e) => {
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

    view! {
        <div class="presentations-page" data-testid="presentations-page">
            <section class="presentation-new">
                <input
                    type="text"
                    placeholder="Názov novej prezentácie"
                    data-testid="presentation-new-name"
                    prop:value=move || new_name.get()
                    on:input=move |ev| new_name.set(event_target_value(&ev))
                />
                <button data-testid="presentation-create" on:click=create>
                    "Nová prezentácia"
                </button>
            </section>
            <PlaylistPicker kinds=vec!["presentation".to_string()] />
            <span class="presentation-status" data-testid="presentation-status">
                {move || status.get()}
            </span>
            {move || match pid.get() {
                None => view! {
                    <p data-testid="presentation-none">"Zatiaľ žiadna prezentácia — vytvor si ju vyššie."</p>
                }.into_any(),
                Some(id) => view! {
                    <>
                        <section class="presentation-items">
                            <ol data-testid="presentation-items">
                                {move || {
                                    let items = view.get().map(|v| v.items).unwrap_or_default();
                                    items.into_iter().enumerate().map(|(i, item)| {
                                        let video_id = item.video_id;
                                        let item_id = item.id;
                                        let ready = item.ready;
                                        view! {
                                            <li class="presentation-item" data-testid="presentation-item" data-kind=item.kind.clone()>
                                                <button
                                                    class="presentation-item-play"
                                                    data-testid="presentation-item-play"
                                                    disabled=!ready
                                                    on:click=move |_| play(video_id)
                                                >
                                                    <span class="presentation-item-title">{item.title.clone()}</span>
                                                    <span class="presentation-item-meta">
                                                        {format!("{} · {}", kind_sk(&item.kind),
                                                            if ready { length_sk(item.duration_ms, &item.kind) } else { "pripravuje sa".to_string() })}
                                                    </span>
                                                </button>
                                                <button data-testid="presentation-item-up" title="Vyššie" on:click=move |_| move_item(i, true)>"↑"</button>
                                                <button data-testid="presentation-item-down" title="Nižšie" on:click=move |_| move_item(i, false)>"↓"</button>
                                                <button data-testid="presentation-item-remove" title="Odstrániť" on:click=move |_| remove(item_id)>"✕"</button>
                                            </li>
                                        }
                                    }).collect_view()
                                }}
                            </ol>
                            <ul class="presentation-imports">
                                {move || view.get().map(|v| v.imports).unwrap_or_default().into_iter().map(|imp| {
                                    let text = match (imp.error, imp.state.as_str()) {
                                        (Some(e), _) => format!("{} — nepodarilo sa: {e}", imp.name),
                                        (None, "waiting") => format!("{} — čaká, kým dobehne iné spracovanie…", imp.name),
                                        (None, _) => format!("{} — spracúva sa…", imp.name),
                                    };
                                    view! { <li data-testid="presentation-import" data-state=imp.state.clone() data-upload=imp.upload_id.clone()>{text}</li> }
                                }).collect_view()}
                                {move || sending.get().into_iter().map(|s| {
                                    let text = match &s.error {
                                        Some(e) => format!("{} — nahrávanie zlyhalo: {e}", s.name),
                                        None => format!("{} — nahrávam {} %", s.name, s.percent),
                                    };
                                    view! { <li data-testid="presentation-sending">{text}</li> }
                                }).collect_view()}
                            </ul>
                        </section>
                        <section class="presentation-add">
                            <label class="presentation-files">
                                "Pridať súbory (obrázky, videá, MP3)"
                                <input
                                    type="file"
                                    multiple=true
                                    accept="image/*,video/*,audio/*"
                                    data-testid="presentation-files"
                                    on:change=on_files
                                />
                            </label>
                            <div class="presentation-youtube">
                                <input
                                    type="url"
                                    placeholder="YouTube odkaz"
                                    data-testid="presentation-youtube-url"
                                    prop:value=move || yt_url.get()
                                    on:input=move |ev| yt_url.set(event_target_value(&ev))
                                />
                                <button data-testid="presentation-youtube-add" on:click=add_yt>
                                    "Pridať YouTube"
                                </button>
                            </div>
                        </section>
                        <section class="presentation-actions">
                            <button
                                class="presentation-to-program"
                                data-testid="presentation-to-program"
                                title="Prepne program (stenu a zvuk do sály) na túto prezentáciu"
                                on:click=to_program
                            >
                                "Na program"
                            </button>
                            <button
                                class="presentation-delete"
                                data-testid="presentation-delete"
                                on:click=delete_presentation
                            >
                                {move || if confirm_delete.get() { "Naozaj zmazať?" } else { "Zmazať prezentáciu" }}
                            </button>
                        </section>
                        <section class="presentation-player">
                            <Player playlist_id=id />
                        </section>
                    </>
                }.into_any(),
            }}
        </div>
    }
}
