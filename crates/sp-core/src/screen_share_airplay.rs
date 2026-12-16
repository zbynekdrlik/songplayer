//! #364: the AirPlay receiver's settings — an iPhone / iPad casting its
//! screen with sound as a sharer of the share source (`-3`).
//!
//! - `airplay_enabled`: only `"true"` (trimmed, any case) is ON; unset,
//!   blank or anything else OFF. Stored lower case.
//! - `airplay_name`: the name the phone lists ("SongPlayer" when blank),
//!   1..=40 characters, printable, no `"` or `\`, not starting with `-`
//!   (it is one argument of the receiver's command line, which reads a
//!   leading `-` as its next option, and a DNS-SD instance name).
//! - `airplay_pin`: the four digits the phone asks for at its first
//!   connection (Apple's PIN pairing); blank = the server makes one the
//!   first time the receiver starts and stores it.

use serde::{Deserialize, Serialize};

pub const SETTING_AIRPLAY_ENABLED: &str = "airplay_enabled";
pub const SETTING_AIRPLAY_NAME: &str = "airplay_name";
pub const SETTING_AIRPLAY_PIN: &str = "airplay_pin";
/// The name when none is set.
pub const DEFAULT_AIRPLAY_NAME: &str = "SongPlayer";
/// The longest name, characters.
pub const MAX_NAME_CHARS: usize = 40;

/// The switch as stored.
pub fn enabled(stored: Option<&str>) -> bool {
    stored.is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

/// The name the receiver announces.
pub fn name(stored: Option<&str>) -> String {
    match stored.map(str::trim) {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => DEFAULT_AIRPLAY_NAME.to_string(),
    }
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

/// The PIN the share page puts into its PIN field: the one the receiver
/// `made` (read back from the status), only into a blank `field`, and only
/// when the page does not know it yet (`known`: the PIN it loaded or filled
/// last). So a PIN the operator blanks on purpose stays blank.
pub fn pin_to_fill(made: Option<&str>, known: Option<&str>, field: &str) -> Option<String> {
    match made {
        Some(m) if field.trim().is_empty() && known != Some(m) => Some(m.to_string()),
        _ => None,
    }
}

/// The PIN the share page knows after a save that succeeded: the PIN it
/// sent, or for a blank one (the receiver makes a new PIN at its next tick,
/// the status shows the old one until then) the PIN the status `shown` at
/// the save.
pub fn known_after_save(sent: &str, shown: Option<&str>) -> Option<String> {
    let sent = sent.trim();
    if sent.is_empty() {
        shown.map(str::to_string)
    } else {
        Some(sent.to_string())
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
    /// A stream's clock (the sound's or the picture's) laid afresh after a
    /// jump in its own stamps.
    pub relays: u64,
    /// Phones refused while another sharer was on.
    pub refused: u64,
    /// A new RTP stream (a new SSRC) inside a session: UxPlay's pipeline
    /// started again, the stream's clock laid afresh.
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
