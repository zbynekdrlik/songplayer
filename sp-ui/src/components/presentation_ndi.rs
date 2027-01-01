//! #415: the editor of an NDI input item, opened under the tiles by "Počítač
//! cez NDI" (a new one) or its tile's ⋯ "Upraviť vstup": the source (typed, or
//! picked from those the server sees on the network, read again every 5 s),
//! what is cut off each side, the sound level, a VBAN stream or
//! the Dante input (#449) the sound comes from instead (then the source may be empty); a new one's title too. The
//! limits and the texts are `sp_core::ndi_item`, the server's own. A refused
//! input keeps what was typed, with the reason under it. What is saved shows
//! on the program at once when the item plays.

use leptos::prelude::*;
use serde::Serialize;
use sp_core::ndi_item::{NdiItem, Typed};

use crate::api;

/// What the editor is open for.
#[derive(Debug, Clone, PartialEq)]
pub enum EditedNdi {
    New,
    /// This item, with its settings as last read.
    Item(i64, NdiItem),
}

#[component]
pub fn PresentationNdi(
    presentation: i64,
    edited: RwSignal<Option<EditedNdi>>,
    on_saved: Callback<()>,
) -> impl IntoView {
    move || {
        edited.get().map(|now| {
            view! { <Editor presentation=presentation now=now edited=edited on_saved=on_saved /> }
        })
    }
}

#[component]
fn Editor(
    presentation: i64,
    now: EditedNdi,
    edited: RwSignal<Option<EditedNdi>>,
    on_saved: Callback<()>,
) -> impl IntoView {
    let (item, input) = match &now {
        EditedNdi::New => (None, NdiItem::default()),
        EditedNdi::Item(item, input) => (Some(*item), input.clone()),
    };
    let title = RwSignal::new(String::new());
    let typed = RwSignal::new(Typed::from(&input));
    let note = RwSignal::new(String::new());
    let saving = RwSignal::new(false);
    let sources = RwSignal::new(None::<Vec<String>>);
    leptos::task::spawn_local(async move {
        // Until the editor is gone.
        while sources.try_get_untracked().is_some() {
            if let Ok(seen) = api::get::<Vec<String>>("/api/v1/ndi/sources").await
                && sources.try_get_untracked().flatten().as_ref() != Some(&seen)
            {
                let _ = sources.try_set(Some(seen));
            }
            gloo_timers::future::TimeoutFuture::new(5_000).await;
        }
    });
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        let input = match typed.get_untracked().item() {
            Ok(input) => input,
            Err(why) => return note.set(why.to_string()),
        };
        note.set(String::new());
        saving.set(true);
        let now = now.clone();
        // The signals may be gone when the answer comes: every read a `try_*`.
        leptos::task::spawn_local(async move {
            let base = format!("/api/v1/presentations/{presentation}");
            let sent = match item {
                Some(item) => {
                    let path = format!("{base}/items/{item}/ndi-input");
                    api::send_json_told(true, &path, &input).await
                }
                None => {
                    #[derive(Serialize)]
                    struct Body {
                        title: String,
                        input: NdiItem,
                    }
                    let title = title.try_get_untracked().unwrap_or_default();
                    let body = Body { title, input };
                    api::send_json_told(false, &format!("{base}/ndi-inputs"), &body).await
                }
            };
            // The editor went meanwhile: the page's own 2 s read shows what
            // was saved.
            if saving.try_set(false).is_some() {
                return;
            }
            match sent {
                Ok(()) => {
                    // Closed, unless another one was opened meanwhile.
                    if edited.try_get_untracked().flatten() == Some(now) {
                        let _ = edited.try_set(None);
                    }
                    on_saved.run(());
                }
                Err(why) => {
                    let _ = note.try_set(format!("Neuložené: {why}"));
                }
            }
        });
    };
    let number = move |label: &'static str,
                       unit: &'static str,
                       testid: &'static str,
                       read: fn(&Typed) -> &String,
                       write: fn(&mut Typed, String)| {
        view! {
            <label>
                {label}
                <input
                    class="pres-input pres-web-n"
                    inputmode="decimal"
                    data-testid=testid
                    prop:value=move || typed.with(|t| read(t).clone())
                    on:input=move |ev| typed.update(|t| write(t, event_target_value(&ev)))
                />
                {unit}
            </label>
        }
    };
    view! {
        <form
            class="pres-web"
            data-testid="presentation-ndi"
            novalidate
            on:submit=move |ev| {
                ev.prevent_default();
                save();
            }
        >
            <span class="pres-web-title">
                {if item.is_some() { "Upraviť počítač cez NDI" } else { "Nový počítač cez NDI" }}
            </span>
            <label class="pres-web-wide">
                "Zdroj"
                <input
                    class="pres-input"
                    placeholder="POČÍTAČ (názov)"
                    data-testid="presentation-ndi-source"
                    prop:value=move || typed.with(|t| t.source.clone())
                    on:input=move |ev| typed.update(|t| t.source = event_target_value(&ev))
                />
            </label>
            <div class="pres-ndi-seen" data-testid="presentation-ndi-seen">
                {move || match sources.get() {
                    None => view! { "Hľadajú sa zdroje v sieti…" }.into_any(),
                    Some(seen) if seen.is_empty() => view! { "V sieti teraz nie je žiadny zdroj NDI." }.into_any(),
                    Some(seen) => seen.into_iter().map(|name| {
                        let picked = name.clone();
                        let is_picked = name.clone();
                        view! {
                            <button type="button" class="pres-btn" data-testid="presentation-ndi-pick"
                                class:pres-btn-primary=move || typed.with(|t| t.source == is_picked)
                                on:click=move |_| typed.update(|t| t.source = picked.clone())>
                                {name}
                            </button>
                        }
                    }).collect_view().into_any(),
                }}
            </div>
            {item.is_none().then(|| view! {
                <label class="pres-web-wide">
                    "Názov"
                    <input
                        class="pres-input"
                        placeholder="podľa zdroja"
                        maxlength="200"
                        data-testid="presentation-ndi-title"
                        prop:value=move || title.get()
                        on:input=move |ev| title.set(event_target_value(&ev))
                    />
                </label>
            })}
            {number("Orezať zľava", "bodov", "presentation-ndi-left", |t| &t.left, |t, v| t.left = v)}
            {number("zhora", "bodov", "presentation-ndi-top", |t| &t.top, |t, v| t.top = v)}
            {number("sprava", "bodov", "presentation-ndi-right", |t| &t.right, |t, v| t.right = v)}
            {number("zdola", "bodov", "presentation-ndi-bottom", |t| &t.bottom, |t, v| t.bottom = v)}
            {number("Hlasitosť", "dB", "presentation-ndi-gain", |t| &t.gain, |t, v| t.gain = v)}
            <label class="pres-web-wide">
                <input
                    type="checkbox"
                    data-testid="presentation-ndi-dante"
                    prop:checked=move || typed.with(|t| t.dante)
                    on:change=move |ev| typed.update(|t| t.dante = event_target_checked(&ev))
                />
                "Zvuk z Dante (hudba z Windows)"
            </label>
            <Show when=move || typed.with(|t| !t.dante)>
            <label class="pres-web-wide">
                "Zvuk z VBAN"
                <input
                    class="pres-input"
                    placeholder="názov prúdu (prázdne = zvuk z NDI)"
                    data-testid="presentation-ndi-stream"
                    prop:value=move || typed.with(|t| t.stream.clone())
                    on:input=move |ev| typed.update(|t| t.stream = event_target_value(&ev))
                />
            </label>
            </Show>
            <Show when=move || typed.with(|t| !t.dante && !t.stream.trim().is_empty())>
                <label>
                    "od počítača"
                    <input
                        class="pres-input"
                        placeholder="hociktorého"
                        data-testid="presentation-ndi-from"
                        prop:value=move || typed.with(|t| t.from.clone())
                        on:input=move |ev| typed.update(|t| t.from = event_target_value(&ev))
                    />
                </label>
                {number("port", "", "presentation-ndi-port", |t| &t.port, |t, v| t.port = v)}
            </Show>
            <button type="submit" class="pres-btn pres-btn-primary" data-testid="presentation-ndi-save"
                disabled=move || saving.get()>
                "Uložiť"
            </button>
            <button type="button" class="pres-btn" data-testid="presentation-ndi-cancel"
                on:click=move |_| edited.set(None)>
                "Zrušiť"
            </button>
            <span class="pres-web-note" data-testid="presentation-ndi-note">{move || note.get()}</span>
        </form>
    }
}
