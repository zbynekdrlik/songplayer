//! Which decoder plays a video: Chromium's own word for it, from the DevTools
//! events of its media players.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Players remembered in one trial.
const MAX_PLAYERS: usize = 200;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Player {
    /// The video decoders in the order they were used; more than one: it fell
    /// back. `D3D11VideoDecoder` is the graphics card, `FFmpegVideoDecoder`
    /// the processor.
    pub video: Vec<String>,
    /// Whether the last one is the graphics card's.
    pub hardware: Option<bool>,
    pub audio: Vec<String>,
    pub size: Option<String>,
}

#[derive(Debug, Default)]
pub struct Players(BTreeMap<String, Player>);

fn add(list: &mut Vec<String>, name: &str) {
    if !name.is_empty() && list.last().is_none_or(|last| last != name) {
        list.push(name.to_string());
    }
}

impl Players {
    /// One DevTools event; those of other domains change nothing.
    pub fn event(&mut self, method: &str, params: &Value) {
        if method != "Media.playerPropertiesChanged" {
            return;
        }
        let (Some(id), Some(properties)) =
            (params["playerId"].as_str(), params["properties"].as_array())
        else {
            return;
        };
        if self.0.len() >= MAX_PLAYERS && !self.0.contains_key(id) {
            return;
        }
        let player = self.0.entry(id.to_string()).or_default();
        for p in properties {
            let value = p["value"].as_str().unwrap_or_default();
            match p["name"].as_str().unwrap_or_default() {
                "kVideoDecoderName" => add(&mut player.video, value),
                "kAudioDecoderName" => add(&mut player.audio, value),
                "kIsPlatformVideoDecoder" => player.hardware = value.parse().ok(),
                "kResolution" => player.size = Some(value.to_string()),
                _ => {}
            }
        }
    }

    /// The players that decoded something.
    pub fn list(&self) -> Vec<Player> {
        let used = |p: &&Player| !p.video.is_empty() || !p.audio.is_empty();
        self.0.values().filter(used).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn changed(name: &str, value: &str) -> Value {
        json!({"playerId": "a", "properties": [{"name": name, "value": value}]})
    }

    const CHANGED: &str = "Media.playerPropertiesChanged";

    #[test]
    fn a_player_names_its_decoders() {
        let mut p = Players::default();
        p.event(CHANGED, &changed("kResolution", "1920x1080"));
        assert_eq!(p.list(), [], "nothing is decoded yet");
        p.event(CHANGED, &changed("kVideoDecoderName", "D3D11VideoDecoder"));
        p.event(CHANGED, &changed("kIsPlatformVideoDecoder", "true"));
        p.event(CHANGED, &changed("kAudioDecoderName", "FFmpegAudioDecoder"));
        let all = p.list();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].video, ["D3D11VideoDecoder"]);
        assert_eq!(all[0].hardware, Some(true));
        assert_eq!(all[0].audio, ["FFmpegAudioDecoder"]);
        assert_eq!(all[0].size.as_deref(), Some("1920x1080"));
    }

    #[test]
    fn a_fall_back_to_the_processor_is_seen() {
        let mut p = Players::default();
        for (name, hardware) in [
            ("D3D11VideoDecoder", "true"),
            ("FFmpegVideoDecoder", "false"),
        ] {
            p.event(CHANGED, &changed("kVideoDecoderName", name));
            p.event(CHANGED, &changed("kVideoDecoderName", name));
            p.event(CHANGED, &changed("kIsPlatformVideoDecoder", hardware));
        }
        assert_eq!(
            p.list()[0].video,
            ["D3D11VideoDecoder", "FFmpegVideoDecoder"]
        );
        assert_eq!(p.list()[0].hardware, Some(false));
    }

    #[test]
    fn other_events_change_nothing() {
        let mut p = Players::default();
        p.event("Media.playersCreated", &json!({"players": ["a"]}));
        p.event(CHANGED, &json!({"playerId": 3}));
        assert_eq!(p.list(), []);
    }
}
