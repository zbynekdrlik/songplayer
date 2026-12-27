//! #364: the AirPlay receiver's settings — an iPhone / iPad casting its
//! screen with sound as a sharer of the share source (`-3`).
//!
//! - `airplay_enabled`: only `"true"` (trimmed, any case) is ON; unset,
//!   blank or anything else OFF. Stored lower case.
//! - `airplay_name`: the name the phone lists (blank: "SongPlayer" and the
//!   node's name, "SongPlayer SNV"), 1..=40 characters, printable, no `"` or `\`, not starting with `-`
//!   (it is one argument of the receiver's command line, which reads a
//!   leading `-` as its next option, and a DNS-SD instance name).
//! - `airplay_pin`: the four digits the phone asks for at its first
//!   connection (Apple's PIN pairing). Blank with the receiver on = the
//!   settings PATCH makes one ([`pin_from`]) in the same write, so the page
//!   reads it back with its save; a box switched on before that gets one
//!   made by the receiver's task. The page never takes a PIN from the
//!   status (ROZHODNUTÉ, #364 round 5): its field is what the operator
//!   typed or what the settings hold.

use serde::{Deserialize, Serialize};

pub const SETTING_AIRPLAY_ENABLED: &str = "airplay_enabled";
pub const SETTING_AIRPLAY_NAME: &str = "airplay_name";
pub const SETTING_AIRPLAY_PIN: &str = "airplay_pin";
/// The name when neither it nor the node's is set.
pub const DEFAULT_AIRPLAY_NAME: &str = "SongPlayer";
/// The longest name, characters.
pub const MAX_NAME_CHARS: usize = 40;

/// The switch as stored.
pub fn enabled(stored: Option<&str>) -> bool {
    stored.is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

/// The name the receiver announces: the stored one, else "SongPlayer" and the
/// node's own name (`node_name`) in capitals.
pub fn name(stored: Option<&str>, node: Option<&str>) -> String {
    let given = |v: Option<&str>| v.map(str::trim).filter(|v| !v.is_empty()).map(String::from);
    given(stored)
        .or_else(|| {
            let named = format!("{DEFAULT_AIRPLAY_NAME} {}", given(node)?.to_uppercase());
            valid_name(&named).then_some(named)
        })
        .unwrap_or_else(|| DEFAULT_AIRPLAY_NAME.to_string())
}

/// A stored PIN that is four digits, else `None` (the server makes one).
pub fn pin(stored: Option<&str>) -> Option<String> {
    let p = stored?.trim();
    valid_pin(p).then(|| p.to_string())
}

fn valid_pin(p: &str) -> bool {
    p.len() == 4 && p.bytes().all(|b| b.is_ascii_digit())
}

fn valid_name(n: &str) -> bool {
    let count = n.chars().count();
    (1..=MAX_NAME_CHARS).contains(&count)
        && !n.starts_with('-')
        && n.chars().all(|c| !c.is_control() && c != '"' && c != '\\')
}

/// A PIN from 4 random bytes (the caller's): each digit one byte mod 10.
pub fn pin_from(bytes: [u8; 4]) -> String {
    bytes.iter().map(|b| char::from(b'0' + b % 10)).collect()
}

/// The settings PATCH check for the three keys; every other key passes
/// unchanged.
pub fn checked(key: &str, value: &str) -> Result<String, String> {
    let v = value.trim();
    match key {
        SETTING_AIRPLAY_ENABLED => match v.to_ascii_lowercase().as_str() {
            s @ ("" | "true" | "false") => Ok(s.to_string()),
            _ => Err(format!("{SETTING_AIRPLAY_ENABLED} must be true or false")),
        },
        SETTING_AIRPLAY_NAME if v.is_empty() || valid_name(v) => Ok(v.to_string()),
        SETTING_AIRPLAY_NAME => Err(format!(
            "{SETTING_AIRPLAY_NAME} must be 1 to {MAX_NAME_CHARS} printable characters without \" or \\, not starting with -"
        )),
        SETTING_AIRPLAY_PIN if v.is_empty() || valid_pin(v) => Ok(v.to_string()),
        SETTING_AIRPLAY_PIN => Err(format!("{SETTING_AIRPLAY_PIN} must be four digits")),
        _ => Ok(value.to_string()),
    }
}

/// The AirPlay panel's three fields (as typed now, or as the page last read
/// them from the settings).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PanelValues {
    pub enabled: bool,
    pub name: String,
    pub pin: String,
}

impl PanelValues {
    /// The keys a save sends (#229): only those whose field differs from
    /// what the page last `read`, so a tab opened before another one saved
    /// never puts an old value back. None = nothing to save.
    pub fn changes(&self, read: &PanelValues) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if self.enabled != read.enabled {
            out.push((
                SETTING_AIRPLAY_ENABLED.to_string(),
                self.enabled.to_string(),
            ));
        }
        if self.name != read.name {
            out.push((SETTING_AIRPLAY_NAME.to_string(), self.name.clone()));
        }
        if self.pin != read.pin {
            out.push((SETTING_AIRPLAY_PIN.to_string(), self.pin.clone()));
        }
        out
    }
}

/// `share.airplay` on `GET /api/v1/program`: the receiver and its streams.
/// The counts run on for the receiver's life (every session).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AirplayStatus {
    pub enabled: bool,
    /// `off` | `running` | `waiting`
    pub state: String,
    #[serde(default)]
    pub reason: Option<String>,
    /// The name the phones list.
    pub name: String,
    /// The PIN a phone asks for (shown to the operator).
    #[serde(default)]
    pub pin: Option<String>,
    #[serde(default)]
    pub pid: Option<u32>,
    pub starts: u64,
    pub exits: u64,
    pub video_packets: u64,
    pub audio_packets: u64,
    /// Datagrams that were no RTP.
    pub bad_packets: u64,
    pub units: u64,
    /// Units dropped for a lost or malformed packet.
    pub broken_units: u64,
    pub lost_packets: u64,
    /// Sound frames of silence filled for lost packets.
    pub filled_frames: u64,
    /// Sound frames dropped as already taken.
    pub stale_frames: u64,
    /// The session's one offset laid afresh on a stamp more than 1 s off its
    /// arrival (both streams move together).
    pub relays: u64,
    /// Phones refused while another sharer was on.
    pub refused: u64,
    /// A new RTP stream (a new SSRC) inside a session: UxPlay's pipeline
    /// started again (its depacketizer restarts; the timeline stays, its
    /// stamps are on the same phone clock).
    #[serde(default)]
    pub new_streams: u64,
    /// The video depacketizer's restarts: a new SSRC, or a jump of the
    /// sequence past its reorder / loss windows.
    #[serde(default)]
    pub video_restarts: u64,
}

/// What the share page says about the receiver, in Slovak (a waiting
/// receiver's technical reason goes in the line's tooltip: `reason`).
pub fn status_line_sk(s: Option<&AirplayStatus>) -> String {
    let Some(s) = s else {
        return "AirPlay: stav sa načítava…".to_string();
    };
    if !s.enabled {
        return "AirPlay je vypnutý — zapnite ho nižšie, ak chcete zdieľať z iPhonu alebo iPadu."
            .to_string();
    }
    match (s.state.as_str(), s.pin.as_deref()) {
        ("running", Some(pin)) => format!(
            "Na iPhone / iPade: Ovládacie centrum → Zrkadlenie obrazovky → „{}“, PIN {pin}. \
             Telefón musí byť na Wi-Fi sály.",
            s.name
        ),
        ("running", None) => format!("AirPlay beží ako „{}“.", s.name),
        _ if s.reason.is_some() => {
            "AirPlay čaká na nové spustenie (dôvod v bublinovej nápovede).".to_string()
        }
        _ => "AirPlay sa spúšťa…".to_string(),
    }
}

#[cfg(test)]
#[path = "screen_share_airplay_tests.rs"]
mod tests;
