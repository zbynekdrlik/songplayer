//! #429 / #364: the Miracast receiver's setting and status — a Windows
//! notebook (Win+K) or an Android phone casting to the hall as a sharer of
//! the share source (`-3`).
//!
//! `cast_enabled`: only `"true"` (trimmed, any case) is ON; anything else
//! OFF, the default, because the receiver needs a Wi-Fi card that is on. The
//! name in the sender's list is the iPhone receiver's (`airplay_name`): one
//! hall has one name.

use serde::{Deserialize, Serialize};

pub const SETTING_CAST_ENABLED: &str = "cast_enabled";

/// The settings PATCH check; every other key passes unchanged.
pub fn checked(key: &str, value: &str) -> Result<String, String> {
    if key != SETTING_CAST_ENABLED {
        return Ok(value.to_string());
    }
    match value.trim().to_ascii_lowercase().as_str() {
        s @ ("" | "true" | "false") => Ok(s.to_string()),
        _ => Err(format!("{SETTING_CAST_ENABLED} must be true or false")),
    }
}

/// `share.cast` on `GET /api/v1/program`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastStatus {
    pub enabled: bool,
    /// The receiver program: `off` | `running` | `waiting`.
    pub state: String,
    /// It says it listens or serves a cast (it started, but does not yet).
    pub ready: bool,
    /// Why it waits, else what ended the last cast.
    #[serde(default)]
    pub reason: Option<String>,
    /// The name the senders list.
    pub name: String,
    #[serde(default)]
    pub pid: Option<u32>,
    pub starts: u64,
    pub exits: u64,
    /// Casts whose stream was opened, since the start.
    pub casts: u64,
}

/// What the share page says about the receiver, in Slovak (its technical
/// reason goes in the line's tooltip).
pub fn status_line_sk(s: Option<&CastStatus>) -> String {
    let Some(s) = s else {
        return "Stav sa načítava…".to_string();
    };
    if !s.enabled {
        return "Príjem je vypnutý.".to_string();
    }
    match s.state.as_str() {
        "running" if s.ready => format!(
            "Windows: klávesy Win + K → „{0}“. Android: Prenášať obrazovku → „{0}“.",
            s.name
        ),
        "waiting" if s.reason.is_some() => {
            "Príjem čaká na nové spustenie (dôvod v bublinovej nápovede).".to_string()
        }
        _ => "Príjem sa spúšťa…".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_switch_is_stored() {
        for (given, stored) in [(" TRUE ", "true"), ("false", "false"), ("", "")] {
            assert_eq!(checked(SETTING_CAST_ENABLED, given).as_deref(), Ok(stored));
        }
        assert_eq!(
            checked(SETTING_CAST_ENABLED, "yes"),
            Err("cast_enabled must be true or false".into())
        );
        assert_eq!(checked("other", " Yes ").as_deref(), Ok(" Yes "));
    }

    fn status(state: &str) -> CastStatus {
        CastStatus {
            enabled: true,
            state: state.into(),
            name: "SongPlayer SNV".into(),
            ..CastStatus::default()
        }
    }

    #[test]
    fn the_page_says_how_to_cast_only_when_it_listens() {
        assert_eq!(status_line_sk(None), "Stav sa načítava…");
        assert_eq!(
            status_line_sk(Some(&CastStatus::default())),
            "Príjem je vypnutý."
        );
        let mut s = status("running");
        assert_eq!(status_line_sk(Some(&s)), "Príjem sa spúšťa…");
        s.ready = true;
        assert_eq!(
            status_line_sk(Some(&s)),
            "Windows: klávesy Win + K → „SongPlayer SNV“. \
             Android: Prenášať obrazovku → „SongPlayer SNV“."
        );
        let mut w = status("waiting");
        assert_eq!(status_line_sk(Some(&w)), "Príjem sa spúšťa…");
        w.reason = Some("no radio".into());
        assert!(status_line_sk(Some(&w)).starts_with("Príjem čaká"));
    }
}
