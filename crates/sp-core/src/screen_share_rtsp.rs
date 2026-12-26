//! #364: Android phones on the share source (`-3`), as the status and the
//! share page see them. Their switch and PIN are AirPlay's
//! ([`crate::screen_share_airplay`]).

use serde::{Deserialize, Serialize};

/// The port phones connect to: the one ScreenStream itself proposes.
pub const RTSP_PORT: u16 = 8554;

/// What a guest types into the app: the user name is not looked at, the
/// password is the PIN, and the app wants a path.
pub fn address(ip: &str, pin: &str) -> String {
    format!("rtsp://tv:{pin}@{ip}:{RTSP_PORT}/tv")
}

/// `share.rtsp` on `GET /api/v1/program`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RtspStatus {
    pub enabled: bool,
    /// What the guest types, `None` while no phone is let in.
    #[serde(default)]
    pub address: Option<String>,
    /// Why no phone is let in although they should be.
    #[serde(default)]
    pub reason: Option<String>,
    pub connections: u64,
    pub wrong_pins: u64,
    pub video_packets: u64,
    pub audio_packets: u64,
    pub bad_packets: u64,
    pub units: u64,
    pub broken_units: u64,
    pub filled_frames: u64,
    pub stale_frames: u64,
    pub relays: u64,
    pub sound_moves: u64,
}

/// The guest's steps, one line each, while phones are let in.
pub fn steps_sk(s: Option<&RtspStatus>) -> Vec<String> {
    let Some(address) = s.and_then(|s| s.address.as_deref()) else {
        return Vec::new();
    };
    vec![
        "Nainštalujte si z Obchodu Play bezplatnú aplikáciu ScreenStream (nie je naša, zobrazuje reklamy)."
            .to_string(),
        "V nej zvoľte „RTSP“ a režim „Client“.".to_string(),
        format!("V „Client settings“ napíšte do „RTSP server address“: {address}"),
        "V „Audio settings“ zapnite „Internal audio“ (Android 10 a novší) a „Audio encoder“ dajte na OPUS, inak sa zvuk neprenesie."
            .to_string(),
        "Stlačte „Start stream“ a povoľte zdieľanie celej obrazovky.".to_string(),
    ]
}

/// What the share page says about Android phones when there are no steps to
/// show.
pub fn status_line_sk(s: Option<&RtspStatus>) -> String {
    match s {
        None => "Android: stav sa načítava…".to_string(),
        Some(s) if !s.enabled => {
            "Telefóny sú vypnuté — zapnite ich vyššie, ak chcete zdieľať z Androidu.".to_string()
        }
        Some(s) if s.address.is_some() => {
            "Telefón musí byť na Wi-Fi sály. Postup na ňom:".to_string()
        }
        Some(s) if s.reason.is_some() => {
            "Android sa nedá prijímať (dôvod v bublinovej nápovede).".to_string()
        }
        Some(_) => "Android sa spúšťa…".to_string(),
    }
}

#[cfg(test)]
#[path = "screen_share_rtsp_tests.rs"]
mod tests;
