//! #415: what a web page asks the person who looks at it, in a box over its
//! picture: the page waits for the answer.

use leptos::html::{Button, Input};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::json;

/// `{"type":"ask",…}` of the server's `api/web_page_view.rs`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Asked {
    pub ask: u64,
    /// Whose question it is.
    pub server: String,
    #[serde(flatten)]
    pub question: Question,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Question {
    Alert { text: String },
    Confirm { text: String },
    Prompt { text: String, default: String },
}

/// `on_answer` gets the question's number and the answer as JSON.
#[component]
pub fn PageAsk(asked: Asked, on_answer: Callback<(u64, String)>) -> impl IntoView {
    let ask = asked.ask;
    let who = if asked.server.is_empty() {
        "Stránka".to_string()
    } else {
        format!("Stránka {}", asked.server)
    };
    let alert = matches!(asked.question, Question::Alert { .. });
    let (title, text, default) = match asked.question {
        Question::Alert { text } => (format!("{who} hovorí:"), text, None),
        Question::Confirm { text } => (format!("{who} sa pýta:"), text, None),
        Question::Prompt { text, default } => (format!("{who} chce text:"), text, Some(default)),
    };
    let who_asks = title.clone();
    let field = NodeRef::<Input>::new();
    let ok = NodeRef::<Button>::new();
    let writes = default.is_some();
    Effect::new(move |_| {
        if let Some(field) = field.get() {
            let _ = field.focus();
            field.select();
        } else if let Some(ok) = ok.get().filter(|_| !writes) {
            let _ = ok.focus();
        }
    });
    let cancel = move || on_answer.run((ask, json!("cancel").to_string()));
    let agree = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let text = field.get_untracked().map(|f| f.value());
        on_answer.run((ask, json!({ "ok": text }).to_string()));
    };
    view! {
        <form
            class="page-ask"
            role="dialog"
            aria-label=who_asks
            data-testid="page-ask"
            on:submit=agree
            on:keydown=move |ev| if ev.key() == "Escape" {
                ev.prevent_default();
                cancel();
            }
        >
            <div class="page-ask-box">
                <div class="page-ask-title" data-testid="page-ask-title">{title}</div>
                <div class="page-ask-text" data-testid="page-ask-text">{text}</div>
                {default.map(|default| view! {
                    <input type="text" class="page-ask-field" data-testid="page-ask-field" aria-label="Odpoveď" maxlength="4096" autocomplete="off" value=default node_ref=field />
                })}
                <div class="page-ask-buttons">
                    {(!alert).then(|| view! {
                        <button type="button" class="preview-btn" data-testid="page-ask-cancel" on:click=move |_| cancel()>"Zrušiť"</button>
                    })}
                    <button type="submit" class="preview-btn page-ask-ok" data-testid="page-ask-ok" node_ref=ok>"OK"</button>
                </div>
            </div>
        </form>
    }
}
