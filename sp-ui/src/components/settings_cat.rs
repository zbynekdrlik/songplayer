//! #248 Nastavenia's categories (mockup v2): the page shows ONE category at a
//! time. Each block is wrapped in `SettingsCat` with its key; the page owns
//! the chosen key (`SettingsCatChoice`, from `/settings#<key>` or a click in
//! the left column) and every other category's blocks are hidden — still in
//! the DOM, so the form keeps every field's value and saves them all.

use leptos::prelude::*;

/// The chosen category's key, provided by the Settings page.
#[derive(Clone, Copy)]
pub struct SettingsCatChoice(pub RwSignal<&'static str>);

#[component]
pub fn SettingsCat(key: &'static str, children: Children) -> impl IntoView {
    let chosen = use_context::<SettingsCatChoice>();
    let hidden = move || chosen.is_some_and(|c| c.0.get() != key);
    view! {
        <div class="settings-cat" data-cat=key class:settings-hidden=hidden>
            {children()}
        </div>
    }
}
