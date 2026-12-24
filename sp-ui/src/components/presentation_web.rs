//! #415: the editor of a web page item, opened under the tiles by "Webová
//! stránka" (a new one) or a page tile's ⋯ "Upraviť stránku": address, size,
//! zoom, sound level, "nechať načítanú"; a new one's title too (a stored one
//! is renamed on its tile). The limits and the texts are
//! `sp_core::web_page`, the server's own. A refused page keeps what was
//! typed, with the reason under it.

use leptos::prelude::*;
use serde::Serialize;
use sp_core::web_page::{Typed, WebPage};

use crate::api;

/// What the editor is open for.
#[derive(Debug, Clone, PartialEq)]
pub enum Edited {
    New,
    /// This item, with its settings as last read.
    Item(i64, WebPage),
}

#[component]
pub fn PresentationWeb(
    presentation: i64,
    edited: RwSignal<Option<Edited>>,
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
    now: Edited,
    edited: RwSignal<Option<Edited>>,
    on_saved: Callback<()>,
) -> impl IntoView {
    let (item, page) = match &now {
        Edited::New => (None, WebPage::default()),
        Edited::Item(item, page) => (Some(*item), page.clone()),
    };
    let title = RwSignal::new(String::new());
    let typed = RwSignal::new(Typed::from(&page));
    let note = RwSignal::new(String::new());
    let saving = RwSignal::new(false);
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        let page = match typed.get_untracked().page() {
            Ok(page) => page,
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
                    let path = format!("{base}/items/{item}/web-page");
                    api::send_json_told(true, &path, &page).await
                }
                None => {
                    #[derive(Serialize)]
                    struct Body {
                        title: String,
                        page: WebPage,
                    }
                    let title = title.try_get_untracked().unwrap_or_default();
                    let body = Body { title, page };
                    api::send_json_told(false, &format!("{base}/web-pages"), &body).await
                }
            };
            // The editor went meanwhile (another page, "Zrušiť"): the page's
            // own 2 s read shows what was saved.
            if saving.try_set(false).is_some() {
                return;
            }
            match sent {
                Ok(()) => {
                    // Closed, unless another page was opened meanwhile.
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
            data-testid="presentation-web"
            novalidate
            on:submit=move |ev| {
                ev.prevent_default();
                save();
            }
        >
            <span class="pres-web-title">
                {if item.is_some() { "Upraviť webovú stránku" } else { "Nová webová stránka" }}
            </span>
            <label class="pres-web-wide">
                "Adresa"
                <input
                    class="pres-input"
                    inputmode="url"
                    placeholder="https://…"
                    data-testid="presentation-web-url"
                    prop:value=move || typed.with(|t| t.url.clone())
                    on:input=move |ev| typed.update(|t| t.url = event_target_value(&ev))
                />
            </label>
            {item.is_none().then(|| view! {
                <label class="pres-web-wide">
                    "Názov"
                    <input
                        class="pres-input"
                        placeholder="podľa adresy"
                        maxlength="200"
                        data-testid="presentation-web-title"
                        prop:value=move || title.get()
                        on:input=move |ev| title.set(event_target_value(&ev))
                    />
                </label>
            })}
            {number("Šírka", "bodov", "presentation-web-width", |t| &t.width, |t, v| t.width = v)}
            {number("Výška", "bodov", "presentation-web-height", |t| &t.height, |t, v| t.height = v)}
            {number("Zväčšenie", "%", "presentation-web-zoom", |t| &t.zoom, |t, v| t.zoom = v)}
            {number("Hlasitosť", "dB", "presentation-web-gain", |t| &t.gain, |t, v| t.gain = v)}
            <label title="Stránka sa nezatvorí, ani keď treba miesto pre inú.">
                <input
                    type="checkbox"
                    data-testid="presentation-web-keep"
                    prop:checked=move || typed.with(|t| t.keep_loaded)
                    on:change=move |ev| typed.update(|t| t.keep_loaded = event_target_checked(&ev))
                />
                "nechať načítanú"
            </label>
            <label class="pres-web-wide">
                "Vlastné CSS"
                <textarea
                    class="pres-input pres-web-css"
                    rows="2"
                    spellcheck="false"
                    placeholder="napr. body { background: black; }"
                    data-testid="presentation-web-css"
                    prop:value=move || typed.with(|t| t.css.clone())
                    on:input=move |ev| typed.update(|t| t.css = event_target_value(&ev))
                />
            </label>
            <button type="submit" class="pres-btn pres-btn-primary" data-testid="presentation-web-save"
                disabled=move || saving.get()>
                "Uložiť"
            </button>
            <button type="button" class="pres-btn" data-testid="presentation-web-cancel"
                on:click=move |_| edited.set(None)>
                "Zrušiť"
            </button>
            <span class="pres-web-note" data-testid="presentation-web-note">{move || note.get()}</span>
        </form>
    }
}
