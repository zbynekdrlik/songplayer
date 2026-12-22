//! The Dante row of Nastavenia "Zvukové výstupy" (#285).

use leptos::prelude::*;
use sp_core::asio_resampling::{AsioFigures, Chip, asio_resampling_chips};
use sp_core::audio_delay::{DANTE_LATENCY_LABEL_SK, dante_latency_hint_sk};
use sp_core::audio_outputs::{OutputEntry, effective_rate};
use sp_core::audio_outputs_save::parse_whole;
use sp_core::dante_status::dante_resampling_chips;

use super::{ProgramOutputs, Unreadable, asio_figures, edit, mark, read};

/// The output `id` when it is an ASIO (or Dante) output that runs: its
/// figures.
pub(super) fn running_asio(live: &ProgramOutputs, id: &str) -> Option<AsioFigures> {
    let o = live.outputs.iter().find(|o| o.id == id)?;
    let a = o.asio.as_ref()?;
    (o.state == "running").then(|| asio_figures(o, a))
}

/// A running ASIO or Dante output's resampling line, empty otherwise. A
/// Dante row names the rate its device converts to: the entry's effective
/// rate against the network rate the server applied (#285).
pub(super) fn resampling_line(
    live: &ProgramOutputs,
    entries: RwSignal<Vec<OutputEntry>>,
    id: &str,
) -> Vec<Chip> {
    let dante = live.outputs.iter().any(|o| o.id == id && o.kind == "dante");
    match running_asio(live, id) {
        Some(f) if dante => {
            let rate = read(entries, id, |e| e.rate);
            dante_resampling_chips(&f, effective_rate(rate, live.audio_network_rate))
        }
        Some(f) => asio_resampling_chips(&f),
        None => Vec::new(),
    }
}

#[component]
pub(super) fn DanteFields(
    id: StoredValue<String>,
    entries: RwSignal<Vec<OutputEntry>>,
    bad: Unreadable,
) -> impl IntoView {
    // The delay still counts the old way: another latency would move the sound.
    let hand_off = move || read(entries, &id.get_value(), |e| e.hand_off_delay);
    view! {
        <span class="audio-output-asio-rate" data-testid="audio-output-dante-rate">
            "Frekvencia: podľa siete, 2 kanály"
        </span>
        <label>
            "Názov zariadenia"
            <input
                type="text"
                autocomplete="off"
                data-testid="audio-output-dante-device"
                prop:value=move || {
                    read(entries, &id.get_value(), |e| {
                        e.dante.as_ref().map(|d| d.device.clone()).unwrap_or_default()
                    })
                }
                on:input=move |ev| {
                    let v = event_target_value(&ev);
                    edit(entries, &id.get_value(), |e| {
                        if let Some(d) = e.dante.as_mut() {
                            d.device = v;
                        }
                    });
                }
            />
        </label>
        // #382: named, the output follows the adapter's address.
        <label title="Názov adaptéra vo Windows. Výstup potom ide z jeho adresy IP, aj keď sa zmení. Celý adaptér tým patrí sieti Dante: MediaPlayer na ňom nepovolí ovládanie ani NDI.">
            "Sieťový adaptér (napr. Dante70)"
            <input
                type="text"
                autocomplete="off"
                data-testid="audio-output-dante-nic"
                prop:value=move || {
                    read(entries, &id.get_value(), |e| {
                        e.dante.as_ref().and_then(|d| d.nic.clone()).unwrap_or_default()
                    })
                }
                on:input=move |ev| {
                    let v = event_target_value(&ev);
                    edit(entries, &id.get_value(), |e| {
                        if let Some(d) = e.dante.as_mut() {
                            d.nic = Some(v).filter(|v| !v.trim().is_empty());
                        }
                    });
                }
            />
        </label>
        <label title="Adresu nechaj vyplnenú aj pri názve sieťového adaptéra: vyberá jednu z viacerých adries, chráni sieť Dante, kým sa adaptér nenájde, a staršia verzia MediaPlayera bez nej nehrá.">
            "IP adresa tohto PC"
            <input
                type="text"
                autocomplete="off"
                data-testid="audio-output-dante-ip"
                prop:value=move || {
                    read(entries, &id.get_value(), |e| {
                        e.dante.as_ref().map(|d| d.ip.clone()).unwrap_or_default()
                    })
                }
                on:input=move |ev| {
                    let v = event_target_value(&ev);
                    edit(entries, &id.get_value(), |e| {
                        if let Some(d) = e.dante.as_mut() {
                            d.ip = v;
                        }
                    });
                }
            />
        </label>
        <label title=move || dante_latency_hint_sk(hand_off())>
            {DANTE_LATENCY_LABEL_SK}
            <input
                type="number"
                min="6"
                max="100"
                autocomplete="off"
                placeholder="predvolená"
                prop:disabled=hand_off
                data-testid="audio-output-dante-latency"
                prop:value=move || {
                    read(entries, &id.get_value(), |e| {
                        let own = e.dante.as_ref().and_then(|d| d.latency_ms);
                        own.map(|ms| ms.to_string()).unwrap_or_default()
                    })
                }
                on:input=move |ev| {
                    // Empty is the default; anything but a whole number is
                    // noted, and refused at save.
                    let row = id.get_value();
                    let text = event_target_value(&ev);
                    let own = parse_whole(&text);
                    // A number field reads "" for text it cannot read too.
                    let unreadable = own.is_none()
                        && (!text.trim().is_empty() || bad_input(&ev));
                    mark(bad, &row, "dante.latency_ms", 0, unreadable);
                    if !unreadable {
                        edit(entries, &row, |e| {
                            if let Some(d) = e.dante.as_mut() {
                                d.latency_ms = own;
                            }
                        });
                    }
                }
            />
        </label>
    }
}

/// The field holds text the browser cannot read as a number.
fn bad_input(ev: &leptos::ev::Event) -> bool {
    event_target::<web_sys::HtmlInputElement>(ev)
        .validity()
        .bad_input()
}
