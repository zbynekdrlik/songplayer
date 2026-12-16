//! Settings form for OBS, Gemini, paid AI (#229 item C), dub, the NDI input
//! "OBS manuál" (#212), the
//! Companion remote control (#213), the program transition (#215; #221 L5
//! deleted the OBS follow and the "podľa OBS" transition), the program's
//! Spout outputs (#239: `SP-program-MAX` and `SP-program`), the downloads'
//! cap, GPU decoding and the 4K upgrade (#223 S13, `video_settings.rs`) and
//! cache configuration. #233: #210's VBAN fieldset moved to "Zvukové výstupy"
//! (`audio_outputs.rs`, the output list), which saves its own two settings;
//! this form MERGES what it saved into `store.settings`, so the list it does
//! not carry survives its save, and it re-reads only the OTHER settings (a
//! `Memo`), so a save of the outputs never resets a field edited here.

use std::collections::HashMap;

use leptos::prelude::*;
use sp_core::config;

use crate::api;
use crate::components::ai_task_settings::AiTaskSettings;
use crate::components::playlist_audio_profile::{FxProfileChoice, FxProfileSection};
use crate::components::presentation_gain_field::{PresentationGainChoice, PresentationGainField};
use crate::components::program_ndi_gain_field::{NdiGainChoice, NdiGainField};
use crate::components::settings_cat::SettingsCat;
use crate::components::video_settings::VideoSettings;
use crate::store::DashboardStore;

/// Helper: find a setting value or return a default.
fn setting_value(settings: &HashMap<String, String>, key: &str, default: &str) -> String {
    settings
        .get(key)
        .cloned()
        .unwrap_or_else(|| default.to_string())
}

/// The dub voices: `speaker` (#184 round H step 2, the default — the speaker's
/// own voice, no pinned prebuilt voice) followed by the six catalogue voices
/// (#184 round C): the stored value with its Slovak descriptive label. Mirrors
/// the vetted catalogue `eval/dubbing/voices.py`.
const DUB_VOICES: &[(&str, &str)] = &[
    (config::DUB_VOICE_SPEAKER, "Hlas rečníka (odporúčané)"),
    ("Charon", "Charon — muž, vecný"),
    ("Orus", "Orus — muž, pevný"),
    ("Puck", "Puck — muž, energický"),
    ("Kore", "Kore — žena, pevná"),
    ("Aoede", "Aoede — žena, ľahká"),
    ("Leda", "Leda — žena, mladá"),
];

/// #215: the `program_transition` choices (the stored value) with their Slovak
/// labels. #221 L5: a fade is the default (the server fades when nothing, or
/// the retired `obs`, is stored).
const PROGRAM_TRANSITIONS: &[(&str, &str)] =
    &[("fade", "Prelínanie (odporúčané)"), ("cut", "Strih")];

/// #221 L5: the choice a stored `program_transition` means, as the server
/// reads it (`TransitionMode::parse`): `cut` is a cut, anything else the
/// default fade.
fn transition_choice(stored: &str) -> String {
    let choice = if stored.trim() == "cut" {
        "cut"
    } else {
        "fade"
    };
    choice.to_string()
}

/// #215: the fade length the server uses for the stored `program_transition_ms`
/// (`sp_core::config::program_transition_ms`, at most 10 s), so the field never
/// shows a value its `min` / `max` would refuse on save.
fn effective_transition_ms(stored: &str) -> String {
    config::program_transition_ms(Some(stored))
        .min(config::MAX_PROGRAM_TRANSITION_MS)
        .to_string()
}

/// The settings "Zvukové výstupy" saves (`audio_outputs.rs`), not this form.
const OUTPUT_SETTINGS: [&str; 2] = [
    config::SETTING_AUDIO_OUTPUTS,
    config::SETTING_AUDIO_NETWORK_RATE,
];

/// What the form shows when the settings did not load.
const NOT_LOADED: &str = "Nastavenia sa nenačítali — uloženie je vypnuté";

/// `loaded`: the Settings page's load of `GET /api/v1/settings` — `None`
/// while it runs, `Some(false)` when it failed. The form saves nothing
/// before it loaded (its fields would hold defaults, its password fields
/// nothing, and a save would write them over the stored values).
#[component]
pub fn SettingsForm(loaded: RwSignal<Option<bool>>) -> impl IntoView {
    let store = use_context::<DashboardStore>().expect("DashboardStore in context");

    let obs_url = RwSignal::new(String::new());
    let obs_password = RwSignal::new(String::new());
    let gemini_key = RwSignal::new(String::new());
    let gemini_model = RwSignal::new(String::new());
    // #229 item C: this node's paid-AI switch (on unless it says off).
    let paid_ai = RwSignal::new(true);
    // #355: which set of playlist sounds plays (SNV's own / PP's).
    let fx_profile = FxProfileChoice::new(store);
    let presentation_gain = PresentationGainChoice::new(store); // #389
    let ndi_gain = NdiGainChoice::new(store); // #403
    // #321: each text AI task's OpenRouter model, as shown.
    let ai_tasks = RwSignal::new(HashMap::<String, String>::new());
    let cache_dir = RwSignal::new(String::new());
    let dub_voice = RwSignal::new(config::DEFAULT_DUB_VOICE.to_string());
    let dub_model = RwSignal::new(config::DEFAULT_DUB_MODEL.to_string());
    // #212: the NDI input "OBS manuál" (off by default, no source).
    let ndi_input_enabled = RwSignal::new(false);
    let ndi_input_source = RwSignal::new(String::new());
    // #213: the Companion remote control (off by default, port 4456, no password).
    let remote_enabled = RwSignal::new(false);
    let remote_port = RwSignal::new(config::DEFAULT_REMOTE_WS_PORT.to_string());
    let remote_password = RwSignal::new(String::new());
    // #215: the program transition (a fade by default).
    let transition_mode = RwSignal::new("fade".to_string());
    let transition_ms = RwSignal::new(config::DEFAULT_PROGRAM_TRANSITION_MS.to_string());
    // #239: the program's Spout outputs, both on unless they say "false".
    let max_enabled = RwSignal::new(config::DEFAULT_PROGRAM_MAX_ENABLED);
    let spout_fhd_enabled = RwSignal::new(config::DEFAULT_PROGRAM_SPOUT_FHD_ENABLED);
    // #223 S13: the downloads' cap ("" = automatic), GPU decoding, the 4K upgrade.
    let max_resolution = RwSignal::new(String::new());
    let hw_decode = RwSignal::new(false);
    let upgrade_enabled = RwSignal::new(false);
    let save_status = RwSignal::new(String::new());
    // #248: saves in flight (a spec waits for 0 after a committed change).
    let pending = RwSignal::new(0_u32);

    // Populate fields from store settings when THEIRS change: the outputs
    // section merges its two keys into `store.settings` on its own save.
    let form_settings = Memo::new(move |_| {
        store.settings.with(|s| {
            s.iter()
                .filter(|(k, _)| !OUTPUT_SETTINGS.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<HashMap<String, String>>()
        })
    });
    let _sync = Effect::new(move |_| {
        let settings = form_settings.get();
        obs_url.set(setting_value(
            &settings,
            config::SETTING_OBS_WEBSOCKET_URL,
            config::DEFAULT_OBS_WEBSOCKET_URL,
        ));
        obs_password.set(setting_value(
            &settings,
            config::SETTING_OBS_WEBSOCKET_PASSWORD,
            "",
        ));
        gemini_key.set(setting_value(&settings, config::SETTING_GEMINI_API_KEY, ""));
        gemini_model.set(setting_value(
            &settings,
            config::SETTING_GEMINI_MODEL,
            config::DEFAULT_GEMINI_MODEL,
        ));
        paid_ai.set(config::paid_ai_enabled(
            settings
                .get(config::SETTING_PAID_AI_ENABLED)
                .map(String::as_str),
        ));
        ai_tasks.set(sp_core::ai_tasks::form_values(|k| settings.get(k).cloned()));
        cache_dir.set(setting_value(
            &settings,
            config::SETTING_CACHE_DIR,
            config::DEFAULT_CACHE_DIR,
        ));
        dub_voice.set(setting_value(
            &settings,
            config::SETTING_DUB_VOICE,
            config::DEFAULT_DUB_VOICE,
        ));
        dub_model.set(setting_value(
            &settings,
            config::SETTING_DUB_MODEL,
            config::DEFAULT_DUB_MODEL,
        ));
        ndi_input_enabled
            .set(setting_value(&settings, config::SETTING_NDI_INPUT_ENABLED, "false") == "true");
        ndi_input_source.set(setting_value(
            &settings,
            config::SETTING_NDI_INPUT_SOURCE,
            "",
        ));
        remote_enabled
            .set(setting_value(&settings, config::SETTING_REMOTE_WS_ENABLED, "false") == "true");
        remote_port.set(setting_value(
            &settings,
            config::SETTING_REMOTE_WS_PORT,
            &config::DEFAULT_REMOTE_WS_PORT.to_string(),
        ));
        remote_password.set(setting_value(
            &settings,
            config::SETTING_REMOTE_WS_PASSWORD,
            "",
        ));
        transition_mode.set(transition_choice(&setting_value(
            &settings,
            config::SETTING_PROGRAM_TRANSITION,
            "",
        )));
        transition_ms.set(effective_transition_ms(&setting_value(
            &settings,
            config::SETTING_PROGRAM_TRANSITION_MS,
            "",
        )));
        max_enabled.set(config::program_max_enabled(
            settings
                .get(config::SETTING_PROGRAM_MAX_ENABLED)
                .map(String::as_str),
        ));
        spout_fhd_enabled.set(config::program_spout_fhd_enabled(
            settings
                .get(config::SETTING_PROGRAM_SPOUT_FHD_ENABLED)
                .map(String::as_str),
        ));
        max_resolution.set(config::max_resolution_choice(
            settings
                .get(config::SETTING_MAX_RESOLUTION)
                .map(String::as_str),
        ));
        hw_decode.set(config::video_hw_decode(
            settings
                .get(config::SETTING_VIDEO_HW_DECODE)
                .map(String::as_str),
        ));
        upgrade_enabled.set(config::video_upgrade_enabled(
            settings
                .get(config::SETTING_VIDEO_UPGRADE_ENABLED)
                .map(String::as_str),
        ));
    });

    // #248: every committed change (a field's `change` — blur / Enter / a
    // checkbox / a select) saves the whole form at once; there is no save
    // button any more. Each save sends the same payload the button did.
    let save = move || {
        if loaded.get_untracked() != Some(true) {
            return;
        }
        // #403 review: a blank / unreadable gain is never sent as 0 dB.
        if let Some(why) = ndi_gain.refusal().or(presentation_gain.refusal()) {
            save_status.set(why.into());
            return;
        }
        let mut settings = HashMap::new();
        settings.insert(config::SETTING_OBS_WEBSOCKET_URL.to_string(), obs_url.get());
        settings.insert(
            config::SETTING_OBS_WEBSOCKET_PASSWORD.to_string(),
            obs_password.get(),
        );
        settings.insert(config::SETTING_GEMINI_API_KEY.to_string(), gemini_key.get());
        settings.insert(config::SETTING_GEMINI_MODEL.to_string(), gemini_model.get());
        // #229 item C: the switch only when it was changed here — a tab
        // opened before it changed elsewhere never sends the old value back.
        let loaded_paid_ai = store
            .settings
            .with_untracked(|s| s.get(config::SETTING_PAID_AI_ENABLED).cloned());
        if let Some(value) = config::paid_ai_to_send(loaded_paid_ai.as_deref(), paid_ai.get()) {
            settings.insert(config::SETTING_PAID_AI_ENABLED.to_string(), value);
        }
        fx_profile.add(&mut settings); // #355: only when changed here
        presentation_gain.add(&mut settings); // #389: only when changed here
        ndi_gain.add(&mut settings); // #403: only when changed here
        // #321: each text AI task setting only when it was changed here.
        let loaded_ai = store
            .settings
            .with_untracked(|s| sp_core::ai_tasks::form_values(|k| s.get(k).cloned()));
        for (key, value) in sp_core::ai_tasks::settings_to_send(&loaded_ai, &ai_tasks.get()) {
            settings.insert(key, value);
        }
        settings.insert(config::SETTING_CACHE_DIR.to_string(), cache_dir.get());
        settings.insert(config::SETTING_DUB_VOICE.to_string(), dub_voice.get());
        settings.insert(config::SETTING_DUB_MODEL.to_string(), dub_model.get());
        settings.insert(
            config::SETTING_NDI_INPUT_ENABLED.to_string(),
            ndi_input_enabled.get().to_string(),
        );
        settings.insert(
            config::SETTING_NDI_INPUT_SOURCE.to_string(),
            ndi_input_source.get().trim().to_string(),
        );
        settings.insert(
            config::SETTING_REMOTE_WS_ENABLED.to_string(),
            remote_enabled.get().to_string(),
        );
        settings.insert(
            config::SETTING_REMOTE_WS_PORT.to_string(),
            remote_port.get().trim().to_string(),
        );
        settings.insert(
            config::SETTING_REMOTE_WS_PASSWORD.to_string(),
            remote_password.get(),
        );
        settings.insert(
            config::SETTING_PROGRAM_TRANSITION.to_string(),
            transition_mode.get(),
        );
        settings.insert(
            config::SETTING_PROGRAM_TRANSITION_MS.to_string(),
            transition_ms.get().trim().to_string(),
        );
        // #239: each Spout switch only when it was changed here (#229's
        // rule) — a tab opened before it changed elsewhere never sends the
        // old value back.
        let (loaded_max, loaded_fhd) = store.settings.with_untracked(|s| {
            (
                s.get(config::SETTING_PROGRAM_MAX_ENABLED).cloned(),
                s.get(config::SETTING_PROGRAM_SPOUT_FHD_ENABLED).cloned(),
            )
        });
        if let Some(value) = config::program_max_to_send(loaded_max.as_deref(), max_enabled.get()) {
            settings.insert(config::SETTING_PROGRAM_MAX_ENABLED.to_string(), value);
        }
        let fhd_checked = spout_fhd_enabled.get();
        if let Some(value) = config::program_spout_fhd_to_send(loaded_fhd.as_deref(), fhd_checked) {
            settings.insert(config::SETTING_PROGRAM_SPOUT_FHD_ENABLED.to_string(), value);
        }
        // #223 S13: each video setting only when it was changed here (#229's rule).
        let (loaded_cap, loaded_hw, loaded_upgrade) = store.settings.with_untracked(|s| {
            (
                s.get(config::SETTING_MAX_RESOLUTION).cloned(),
                s.get(config::SETTING_VIDEO_HW_DECODE).cloned(),
                s.get(config::SETTING_VIDEO_UPGRADE_ENABLED).cloned(),
            )
        });
        let cap = max_resolution.get();
        if let Some(value) = config::max_resolution_to_send(loaded_cap.as_deref(), &cap) {
            settings.insert(config::SETTING_MAX_RESOLUTION.to_string(), value);
        }
        if let Some(value) = config::video_hw_decode_to_send(loaded_hw.as_deref(), hw_decode.get())
        {
            settings.insert(config::SETTING_VIDEO_HW_DECODE.to_string(), value);
        }
        let upgrade = upgrade_enabled.get();
        if let Some(value) = config::video_upgrade_to_send(loaded_upgrade.as_deref(), upgrade) {
            settings.insert(config::SETTING_VIDEO_UPGRADE_ENABLED.to_string(), value);
        }

        // #229: the server answers the settings PATCH 204 with no body, so it
        // is saved through the helper that reads no body.
        pending.update(|n| *n += 1);
        save_status.set("Ukladám…".into());
        leptos::task::spawn_local(async move {
            let result = api::patch_json_empty("/api/v1/settings", &settings).await;
            pending.update(|n| *n -= 1);
            match result {
                Ok(()) => {
                    save_status.set("Uložené".into());
                    // #233: MERGE what this form saved — the outputs section
                    // reads `audio_outputs` from the same map; replacing it
                    // would blank the outputs list (Review Focus 1).
                    store.settings.update(move |s| s.extend(settings));
                }
                Err(_) => {
                    save_status.set("Chyba pri ukladaní".into());
                }
            }
        });
    };
    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        save();
    };
    let on_change = move |_: leptos::ev::Event| save();

    view! {
        <form
            autocomplete="off"
            class="settings-form"
            on:submit=on_submit
            on:change=on_change
        >
            <SettingsCat key="connections">
                <fieldset>
                    <legend>"OBS WebSocket"</legend>
                    <label>
                        "URL"
                        <input
                            type="text"
                            autocomplete="off"
                            prop:value=move || obs_url.get()
                            on:input=move |ev| obs_url.set(event_target_value(&ev))
                        />
                    </label>
                    <label>
                        "Heslo"
                        <input
                            type="password"
                            autocomplete="new-password"
                            prop:value=move || obs_password.get()
                            on:input=move |ev| obs_password.set(event_target_value(&ev))
                        />
                    </label>
                </fieldset>
            </SettingsCat>

            <SettingsCat key="ai">
                <fieldset>
                    <legend>"Google Gemini"</legend>
                    <label>
                        "API kľúč"
                        <input
                            type="password"
                            autocomplete="new-password"
                            prop:value=move || gemini_key.get()
                            on:input=move |ev| gemini_key.set(event_target_value(&ev))
                        />
                    </label>
                    <label>
                        "Model"
                        <input
                            type="text"
                            autocomplete="off"
                            data-testid="settings-gemini-model"
                            prop:value=move || gemini_model.get()
                            on:input=move |ev| gemini_model.set(event_target_value(&ev))
                        />
                    </label>
                </fieldset>
            </SettingsCat>

            <SettingsCat key="ai">
                <fieldset data-testid="settings-paid-ai">
                    <legend>"Platené AI"</legend>
                    <label title="Vypnuté: tento uzol nevolá Gemini ani OpenRouter — texty a metadáta berie od susedného uzla, preklad a dabing čakajú, kým sa zapne">
                        <input
                            type="checkbox"
                            data-testid="settings-paid-ai-enabled"
                            prop:checked=move || paid_ai.get()
                            on:change=move |ev| paid_ai.set(event_target_checked(&ev))
                        />
                        "Povoliť platené AI spracovanie"
                    </label>
                </fieldset>
            </SettingsCat>

            <SettingsCat key="ai">
                <AiTaskSettings values=ai_tasks />
            </SettingsCat>

            <SettingsCat key="outputs">
                <NdiGainField state=ndi_gain />
            </SettingsCat>

            <SettingsCat key="playlist-audio">
                <FxProfileSection state=fx_profile />
                <PresentationGainField state=presentation_gain />
            </SettingsCat>

            <SettingsCat key="dabing">
                <fieldset>
                    <legend>"Dabing"</legend>
                    <label>
                        "Hlas dabingu"
                        <select
                            data-testid="settings-dub-voice"
                            prop:value=move || dub_voice.get()
                            on:change=move |ev| dub_voice.set(event_target_value(&ev))
                        >
                            {DUB_VOICES
                                .iter()
                                .map(|(value, label)| {
                                    view! { <option value=*value>{*label}</option> }
                                })
                                .collect_view()}
                        </select>
                    </label>
                    <label>
                        "Model dabingu"
                        <input
                            type="text"
                            autocomplete="off"
                            data-testid="settings-dub-model"
                            prop:value=move || dub_model.get()
                            on:input=move |ev| dub_model.set(event_target_value(&ev))
                        />
                    </label>
                </fieldset>
            </SettingsCat>

            <SettingsCat key="inputs">
                <fieldset data-testid="settings-ndi-input">
                    <legend>"Vstup NDI „OBS manuál“"</legend>
                    <label>
                        <input
                            type="checkbox"
                            data-testid="settings-ndi-input-enabled"
                            prop:checked=move || ndi_input_enabled.get()
                            on:change=move |ev| ndi_input_enabled.set(event_target_checked(&ev))
                        />
                        "Prijímať zdroj NDI a ponúknuť ho na program"
                    </label>
                    <label>
                        "Zdroj NDI (STROJ (stream))"
                        <input
                            type="text"
                            autocomplete="off"
                            data-testid="settings-ndi-input-source"
                            placeholder="CG-OBS (manual)"
                            prop:value=move || ndi_input_source.get()
                            on:input=move |ev| ndi_input_source.set(event_target_value(&ev))
                        />
                    </label>
                </fieldset>
            </SettingsCat>

            <SettingsCat key="inputs">
                <fieldset data-testid="settings-remote">
                    <legend>"Diaľkové ovládanie (Companion)"</legend>
                    <label>
                        <input
                            type="checkbox"
                            data-testid="settings-remote-enabled"
                            prop:checked=move || remote_enabled.get()
                            on:change=move |ev| remote_enabled.set(event_target_checked(&ev))
                        />
                        "Ovládať program zo Stream Decku cez obs-websocket (Companion)"
                    </label>
                    <label>
                        "Port"
                        <input
                            type="number"
                            autocomplete="off"
                            min="1"
                            max="65535"
                            data-testid="settings-remote-port"
                            prop:value=move || remote_port.get()
                            on:input=move |ev| remote_port.set(event_target_value(&ev))
                        />
                    </label>
                    <label>
                        "Heslo (nepovinné)"
                        <input
                            type="password"
                            autocomplete="new-password"
                            data-testid="settings-remote-password"
                            prop:value=move || remote_password.get()
                            on:input=move |ev| remote_password.set(event_target_value(&ev))
                        />
                    </label>
                </fieldset>
            </SettingsCat>

            <SettingsCat key="program">
                <fieldset data-testid="settings-program-transition">
                    <legend>"Prechody programu (SP-program)"</legend>
                    <label>
                        "Prechod"
                        <select
                            data-testid="settings-program-transition-kind"
                            prop:value=move || transition_mode.get()
                            on:change=move |ev| transition_mode.set(event_target_value(&ev))
                        >
                            {PROGRAM_TRANSITIONS
                                .iter()
                                .map(|(value, label)| {
                                    view! { <option value=*value>{*label}</option> }
                                })
                                .collect_view()}
                        </select>
                    </label>
                    <label>
                        "Dĺžka prelínania (ms)"
                        <input
                            type="number"
                            autocomplete="off"
                            min="1"
                            max=config::MAX_PROGRAM_TRANSITION_MS.to_string()
                            data-testid="settings-program-transition-ms"
                            prop:value=move || transition_ms.get()
                            on:input=move |ev| transition_ms.set(event_target_value(&ev))
                        />
                    </label>
                </fieldset>
            </SettingsCat>

            <SettingsCat key="video">
                <fieldset data-testid="settings-spout">
                    <legend>"Výstupy Spout (Resolume)"</legend>
                    <label>
                        <input
                            type="checkbox"
                            data-testid="settings-max-enabled"
                            prop:checked=move || max_enabled.get()
                            on:change=move |ev| max_enabled.set(event_target_checked(&ev))
                        />
                        "Posielať SP-program-MAX (3840×2160) cez Spout"
                    </label>
                    <label title="Obraz programu SP-program v rozlíšení 1920×1080, ten istý ako na NDI. Posiela sa len spolu so SP-program-MAX.">
                        <input
                            type="checkbox"
                            data-testid="settings-spout-fhd-enabled"
                            prop:checked=move || spout_fhd_enabled.get()
                            prop:disabled=move || !max_enabled.get()
                            on:change=move |ev| spout_fhd_enabled.set(event_target_checked(&ev))
                        />
                        "Posielať SP-program (1920×1080) cez Spout"
                    </label>
                    <span class="settings-hint" data-testid="settings-spout-fhd-hint">
                        {move || {
                            if max_enabled.get() {
                                ""
                            } else {
                                "SP-program cez Spout beží len so zapnutým SP-program-MAX."
                            }
                        }}
                    </span>
                </fieldset>
            </SettingsCat>

            <SettingsCat key="video">
                <VideoSettings
                    max_resolution=max_resolution
                    hw_decode=hw_decode
                    upgrade_enabled=upgrade_enabled
                />
            </SettingsCat>

            <SettingsCat key="system">
                <fieldset>
                    <legend>"Vyrovnávacia pamäť"</legend>
                    <label>
                        "Priečinok"
                        <input
                            type="text"
                            autocomplete="off"
                            prop:value=move || cache_dir.get()
                            on:input=move |ev| cache_dir.set(event_target_value(&ev))
                        />
                    </label>
                </fieldset>
            </SettingsCat>

            <div class="form-actions">
                <span
                    class="save-status"
                    data-testid="settings-save-status"
                    data-pending=move || pending.get().to_string()
                >
                    {move || {
                        if loaded.get() == Some(false) {
                            NOT_LOADED.to_string()
                        } else {
                            save_status.get()
                        }
                    }}
                </span>
            </div>
        </form>
    }
}
