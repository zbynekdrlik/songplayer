//! #405: the settings the rig-service contract carries: an explicit list
//! ([`tree`]), each with the bounds of the module that owns it, and what a
//! `PUT` writes ([`writes`]). Pure but for [`load`].
//!
//! Never here: a secret, an output's transport (a wrong driver, address or
//! channel silences the hall: Nastavenia only), adding or removing an
//! output.

use std::collections::HashMap;

use sha2::{Digest, Sha256};
use sp_core::audio_fx::{GAIN_MAX_DB as VOLUME_MAX_DB, GAIN_MIN_DB as VOLUME_MIN_DB};
use sp_core::audio_fx_profile::{self, FxProfile, SETTING_AUDIO_FX_PROFILE};
use sp_core::audio_outputs::{ListError, OutputEntry, validate_list};
use sp_core::config::{
    MAX_PROGRAM_TRANSITION_MS, MIN_PROGRAM_TRANSITION_MS, SETTING_AUDIO_OUTPUTS,
    SETTING_PROGRAM_TRANSITION, SETTING_PROGRAM_TRANSITION_MS, program_transition_ms,
};
use sp_core::gpu_clocks::{SETTING_GPU_CLOCKS_HOLD, gpu_clocks_hold};
use sp_core::output_gain::{self, GAIN_MAX_DB, GAIN_MIN_DB, SETTING_PROGRAM_NDI_GAIN_DB};
use sp_core::presentation_gain::{self, SETTING_PRESENTATION_GAIN_DB};
use sp_core::rig::SETTING_RIG_MACHINE_NAME;
use sqlx::SqlitePool;

use super::tree::{Change, Field, Kind, Node, Target, Value};
use crate::playback::audio_out_config::{Stored, parse_stored};
use crate::playback::program_transition::TransitionMode;

/// The settings the contract's routes read, and no other row: the seven the
/// config is made of, and the machine's name for the status.
pub const KEYS: [&str; 8] = [
    SETTING_AUDIO_OUTPUTS,
    SETTING_PROGRAM_NDI_GAIN_DB,
    SETTING_PRESENTATION_GAIN_DB,
    SETTING_AUDIO_FX_PROFILE,
    SETTING_PROGRAM_TRANSITION,
    SETTING_PROGRAM_TRANSITION_MS,
    SETTING_GPU_CLOCKS_HOLD,
    SETTING_RIG_MACHINE_NAME,
];

/// The stored values of [`KEYS`], read in one statement: a save between two
/// reads never shows half of itself.
pub async fn load(pool: &SqlitePool) -> Result<HashMap<String, String>, sqlx::Error> {
    let mut query = sqlx::query_as::<_, (String, String)>(
        "SELECT key, value FROM settings WHERE key IN (?, ?, ?, ?, ?, ?, ?, ?)",
    );
    for key in KEYS {
        query = query.bind(key);
    }
    Ok(query.fetch_all(pool).await?.into_iter().collect())
}

fn gain(min: f64, max: f64) -> Kind {
    Kind::Number {
        min,
        max,
        whole: false,
        unit: "dB",
    }
}

fn setting(title: &str, hint: &'static str, kind: Kind, value: Value, key: &'static str) -> Node {
    Node::Field(Field {
        title: title.to_string(),
        hint,
        kind,
        value,
        target: Target::Setting(key),
    })
}

/// One output: its name (read only), its switch, its gain. Its group is
/// titled by its name, so the form names the output and not its id.
fn output(e: &OutputEntry) -> (String, Node) {
    let field = |title: &str, hint, kind, value, target| {
        Node::Field(Field {
            title: title.to_string(),
            hint,
            kind,
            value,
            target,
        })
    };
    let members = vec![
        (
            "name".to_string(),
            field(
                "Názov",
                "Mení sa v Nastaveniach MediaPlayera.",
                Kind::ReadOnly,
                Value::Text(e.name.clone()),
                Target::Nowhere,
            ),
        ),
        (
            "enabled".to_string(),
            field(
                "Zapnutý",
                "Vypnutý výstup neposiela nič.",
                Kind::Bool,
                Value::Bool(e.enabled),
                Target::OutputEnabled(e.id.clone()),
            ),
        ),
        (
            "gain_db".to_string(),
            field(
                "Zisk",
                output_gain::OUTPUT_TOOLTIP_SK,
                gain(GAIN_MIN_DB, GAIN_MAX_DB),
                Value::Number(e.gain_db + 0.0),
                Target::OutputGain(e.id.clone()),
            ),
        ),
    ];
    let node = Node::Group {
        title: e.name.clone(),
        hint: "",
        members,
    };
    (e.id.clone(), node)
}

/// The config as SongPlayer plays it from the stored settings (a value a
/// module reads as its default or clamps shows so here too).
pub fn tree(stored: &HashMap<String, String>) -> Node {
    let raw = |key: &str| stored.get(key).map(String::as_str);
    let kind = TransitionMode::parse(raw(SETTING_PROGRAM_TRANSITION))
        .map_or(TransitionMode::NAMES[0], TransitionMode::as_str);
    let ms = program_transition_ms(raw(SETTING_PROGRAM_TRANSITION_MS));
    let transition = Node::Group {
        title: "Prechod programu".to_string(),
        hint: "Ako sa mení zdroj programu pri každom strihu.",
        members: vec![
            (
                "kind".to_string(),
                setting(
                    "Druh",
                    "fade = prelínanie, cut = strih",
                    Kind::Choice(TransitionMode::NAMES.to_vec()),
                    Value::Text(kind.to_string()),
                    SETTING_PROGRAM_TRANSITION,
                ),
            ),
            (
                "ms".to_string(),
                setting(
                    "Dĺžka prelínania",
                    "",
                    Kind::Number {
                        min: f64::from(MIN_PROGRAM_TRANSITION_MS),
                        max: f64::from(MAX_PROGRAM_TRANSITION_MS),
                        whole: true,
                        unit: "ms",
                    },
                    Value::Number(f64::from(ms.min(MAX_PROGRAM_TRANSITION_MS))),
                    SETTING_PROGRAM_TRANSITION_MS,
                ),
            ),
        ],
    };
    let members = vec![
        (
            "audio_outputs",
            Node::Group {
                title: "Zvukové výstupy".to_string(),
                hint: "Výstup sa pridáva, odoberá a smeruje v Nastaveniach MediaPlayera.",
                members: outputs(stored).entries.iter().map(output).collect(),
            },
        ),
        (
            SETTING_PROGRAM_NDI_GAIN_DB,
            setting(
                "Zisk zvuku NDI SP-program",
                output_gain::NDI_TOOLTIP_SK,
                gain(GAIN_MIN_DB, GAIN_MAX_DB),
                Value::Number(output_gain::gain_db(raw(SETTING_PROGRAM_NDI_GAIN_DB)) + 0.0),
                SETTING_PROGRAM_NDI_GAIN_DB,
            ),
        ),
        (
            SETTING_PRESENTATION_GAIN_DB,
            setting(
                "Hlasitosť všetkých prezentácií",
                presentation_gain::TOOLTIP_SK,
                gain(VOLUME_MIN_DB, VOLUME_MAX_DB),
                Value::Number(presentation_gain::gain_db(raw(SETTING_PRESENTATION_GAIN_DB)) + 0.0),
                SETTING_PRESENTATION_GAIN_DB,
            ),
        ),
        (
            SETTING_AUDIO_FX_PROFILE,
            setting(
                audio_fx_profile::LABEL_SK,
                "snv = vlastné nastavenie tohto uzla, pp = spoločná akcia s PP (nastavenie z PP)",
                Kind::Choice(FxProfile::ALL.map(FxProfile::as_str).to_vec()),
                Value::Text(
                    audio_fx_profile::profile(raw(SETTING_AUDIO_FX_PROFILE))
                        .as_str()
                        .to_string(),
                ),
                SETTING_AUDIO_FX_PROFILE,
            ),
        ),
        ("program_transition", transition),
        (
            SETTING_GPU_CLOCKS_HOLD,
            setting(
                "Držať takty grafickej karty",
                "Pri prehrávaní videa drží takty karty NVIDIA pevné, aby sa stena nezasekla.",
                Kind::Bool,
                Value::Bool(gpu_clocks_hold(raw(SETTING_GPU_CLOCKS_HOLD))),
                SETTING_GPU_CLOCKS_HOLD,
            ),
        ),
    ];
    Node::Group {
        title: "MediaPlayer".to_string(),
        hint: "",
        members: members
            .into_iter()
            .map(|(key, node)| (key.to_string(), node))
            .collect(),
    }
}

fn outputs(stored: &HashMap<String, String>) -> Stored {
    parse_stored(stored.get(SETTING_AUDIO_OUTPUTS).map(String::as_str))
}

/// The config's version: a strong ETag over its JSON.
pub fn etag(config: &str) -> String {
    let hash = Sha256::digest(config.as_bytes());
    let hex: String = hash.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("\"{hex}\"")
}

/// Whether an `If-Match` names `etag`: exactly, or in its list. `*` (any
/// version) is no match: a save must say which config it changes.
pub fn matches(if_match: Option<&str>, etag: &str) -> bool {
    if_match.is_some_and(|sent| sent.split(',').any(|tag| tag.trim() == etag))
}

/// What `changes` write, as a settings PATCH's map
/// (`api::settings::prepare`), or why the output list refuses them.
pub fn writes(
    stored: &HashMap<String, String>,
    changes: &[Change],
) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    let mut list: Option<Vec<OutputEntry>> = None;
    for change in changes {
        let id = match &change.target {
            Target::Setting(key) => {
                out.insert((*key).to_string(), change.after.stored());
                continue;
            }
            Target::OutputEnabled(id) | Target::OutputGain(id) => id,
            Target::Nowhere => continue,
        };
        if list.is_none() {
            list = Some(whole_list(stored)?);
        }
        let entry = list
            .iter_mut()
            .flatten()
            .find(|e| e.id == *id)
            .ok_or_else(|| format!("{} is no output any more", change.path))?;
        match change.after {
            Value::Bool(on) => entry.enabled = on,
            Value::Number(db) => entry.gain_db = db,
            Value::Text(_) => {}
        }
    }
    if let Some(list) = list {
        validate_list(&list).map_err(|e| match e {
            ListError::Entry(e) => {
                format!("audio_outputs.{}.{} {}", e.id, e.field, e.problem.text())
            }
            other => other.to_string(),
        })?;
        let text = serde_json::to_string(&list)
            .map_err(|_| "audio_outputs could not be written".to_string())?;
        out.insert(SETTING_AUDIO_OUTPUTS.to_string(), text);
    }
    Ok(out)
}

/// The stored outputs, every one of them: a write replaces the whole list,
/// so an entry this version cannot read would be lost with it.
fn whole_list(stored: &HashMap<String, String>) -> Result<Vec<OutputEntry>, String> {
    let read = outputs(stored);
    match read.problems.first() {
        None => Ok(read.entries),
        Some(problem) => Err(format!(
            "audio_outputs cannot be changed here while a stored output is unreadable: {problem}"
        )),
    }
}

#[cfg(test)]
#[path = "config_tests.rs"]
pub(crate) mod tests;
