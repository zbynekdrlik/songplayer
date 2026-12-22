//! The built-in pages and what must be true of each: the same judgement in the
//! selftest and in a trial on a real PC.

use std::fmt::Debug;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{Action, Step, TrialConfig};
use crate::pages::CLIP_COLOUR;
use crate::report::{HostReport, colour_distance};

/// A decoded colour may differ by this much.
const DECODED: u8 = 12;
const TONE_HZ: f64 = 1000.0;
/// The name of the pixel read from the clip, and of the picture saved.
const CLIP: &str = "clip";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BuiltIn {
    /// An animation with a readable picture number.
    Numbered,
    /// A 1 kHz sine.
    Tone,
    /// H.264 with a 1 kHz AAC sound: 640x360, 30 pictures a second.
    Clip,
    /// The same at 1920x1080, 60 pictures a second.
    #[serde(rename = "clip-1080")]
    Clip1080,
    /// The same at 3840x2160, 60 pictures a second.
    #[serde(rename = "clip-2160")]
    Clip2160,
}

/// How strict the judgement is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// It works. All that a machine without a graphics card can show.
    Works,
    /// It is also good enough for the wall: nothing lost or late, and the
    /// graphics card decodes.
    Smooth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub what: String,
    pub ok: bool,
    /// The measured values.
    pub seen: String,
}

#[derive(Default)]
struct Findings(Vec<Finding>);

impl Findings {
    fn add(&mut self, what: &str, ok: bool, seen: impl Debug) {
        self.0.push(Finding {
            what: what.to_string(),
            ok,
            seen: format!("{seen:?}"),
        });
    }
}

impl BuiltIn {
    pub fn path(self) -> &'static str {
        match self {
            Self::Numbered => "/numbered",
            Self::Tone => "/tone",
            Self::Clip => "/video?clip.mp4",
            Self::Clip1080 => "/video?clip-1080.mp4",
            Self::Clip2160 => "/video?clip-2160.mp4",
        }
    }

    /// The clip's pictures per second.
    fn clip_fps(self) -> Option<u32> {
        match self {
            Self::Numbered | Self::Tone => None,
            Self::Clip => Some(30),
            Self::Clip1080 | Self::Clip2160 => Some(60),
        }
    }

    /// Have the host measure what [`BuiltIn::judge`] looks at.
    pub fn prepare(self, cfg: &mut TrialConfig) {
        cfg.page = Some(self);
        cfg.numbered = self == Self::Numbered;
        if self != Self::Numbered {
            cfg.tone_hz = Some(TONE_HZ);
        }
        if self.clip_fps().is_some() {
            let at_ms = cfg.duration_ms / 2;
            let name = CLIP.to_string();
            let (x, y) = (cfg.width as i32 / 2, cfg.height as i32 * 5 / 6);
            cfg.steps.extend([
                Step {
                    at_ms,
                    action: Action::Probe {
                        name: name.clone(),
                        x,
                        y,
                    },
                },
                Step {
                    at_ms,
                    action: Action::Snapshot { name },
                },
            ]);
        }
    }

    pub fn judge(self, cfg: &TrialConfig, host: &HostReport, need: Need) -> Vec<Finding> {
        let mut all = Findings::default();
        let seconds = cfg.duration_ms as f64 / 1000.0;
        match self {
            Self::Numbered => numbered(&mut all, cfg, host, need, seconds),
            Self::Tone => tone(&mut all, host, need, seconds),
            Self::Clip | Self::Clip1080 | Self::Clip2160 => {
                let fps = self.clip_fps().unwrap_or_default();
                clip(&mut all, host, need, seconds * f64::from(fps));
                if need == Need::Smooth && self != Self::Clip {
                    // Chromium decodes small pictures on the processor by choice.
                    let on_card = host.players.iter().any(|p| p.hardware == Some(true));
                    all.add("the graphics card decodes", on_card, &host.players);
                }
            }
        }
        all.0
    }
}

fn numbered(all: &mut Findings, cfg: &TrialConfig, host: &HostReport, need: Need, seconds: f64) {
    let pictures = &host.pictures;
    let n = pictures.numbers.clone().unwrap_or_default();
    let readable = n.read > 0 && n.read * 100 >= pictures.pictures * 95;
    all.add(
        "the numbers are read",
        readable,
        (n.read, pictures.pictures),
    );
    let new = n.read.saturating_sub(n.repeated) as f64 / seconds;
    let share = if need == Need::Works { 1.0 / 3.0 } else { 0.98 };
    all.add(
        &format!("new pictures a second, of {}", cfg.fps),
        new >= share * f64::from(cfg.fps),
        new,
    );
    if need == Need::Smooth {
        all.add("no picture is lost", n.lost == 0, n.lost);
        all.add(
            "no new picture is late",
            n.new_late == 0,
            (n.new_late, &n.new_ms),
        );
    }
}

fn tone(all: &mut Findings, host: &HostReport, need: Need, seconds: f64) {
    let sound = &host.sound;
    let tone = sound.tone.clone().unwrap_or_default();
    let near = (tone.measured_hz - TONE_HZ).abs() < 1.0;
    all.add("the sine is 1 kHz", near, tone.measured_hz);
    let whole = near && tone.breaks == 0 && tone.dropouts == 0 && sound.time_gaps == 0;
    all.add("the sine is whole", whole, (&tone, sound.time_gaps));
    let enough = sound.seconds > 0.8 * seconds;
    all.add("the sound lasts", enough, sound.seconds);
    if need == Need::Smooth {
        let late = (sound.late_blocks, &sound.arrival_ms);
        all.add("no sound block is late", enough && late.0 == 0, late);
    }
}

fn clip(all: &mut Findings, host: &HostReport, need: Need, expected: f64) {
    let colour = host.probes.get(CLIP).copied();
    let right = colour.is_some_and(|c| colour_distance(c, CLIP_COLOUR) <= DECODED);
    all.add("the clip's colour is right", right, colour);
    let element = host
        .media
        .values()
        .map(|m| &m["elements"][0])
        .find(|e| !e.is_null())
        .cloned()
        .unwrap_or(Value::Null);
    let count = |name: &str| element[name].as_u64().unwrap_or(0);
    let (frames, dropped) = (count("frames"), count("dropped"));
    // The page says its state once a second, so the last second may be missing.
    let share = if need == Need::Works { 0.2 } else { 0.8 };
    let decoded = frames as f64 >= share * expected && count("audioBytes") > 0;
    all.add("both streams are decoded", decoded, &element);
    let known = host.players.iter().any(|p| p.hardware.is_some());
    all.add("the video decoder is known", known, &host.players);
    let hz = host.sound.tone.clone().unwrap_or_default().measured_hz;
    let near = (hz - TONE_HZ).abs() < 5.0;
    all.add("the AAC sound is the 1 kHz tone", near, hz);
    if need == Need::Smooth {
        all.add("no frame is dropped", decoded && dropped == 0, dropped);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::{Numbers, PaintStats, Spread};
    use crate::media::Player;
    use crate::tone::{SoundStats, ToneStats};
    use serde_json::json;
    use std::path::Path;

    fn cfg(page: BuiltIn) -> TrialConfig {
        let mut c = TrialConfig::new("http://a", 10_000, Path::new("/o"), Path::new("/p"));
        page.prepare(&mut c);
        c
    }

    fn failed(page: BuiltIn, host: &HostReport, need: Need) -> Vec<String> {
        let all = page.judge(&cfg(page), host, need);
        assert!(all.len() >= 2);
        all.into_iter().filter(|f| !f.ok).map(|f| f.what).collect()
    }

    fn pictures(numbers: Numbers) -> HostReport {
        HostReport {
            pictures: PaintStats {
                pictures: numbers.read,
                numbers: Some(numbers),
                ..PaintStats::default()
            },
            ..HostReport::default()
        }
    }

    fn played(hardware: bool, dropped: u64) -> HostReport {
        HostReport {
            probes: [(CLIP.to_string(), CLIP_COLOUR)].into(),
            media: [(
                "a".to_string(),
                json!({"elements": [{"frames": 590, "dropped": dropped, "audioBytes": 9}]}),
            )]
            .into(),
            players: vec![Player {
                video: vec!["x".into()],
                hardware: Some(hardware),
                ..Player::default()
            }],
            sound: SoundStats {
                tone: Some(ToneStats {
                    measured_hz: 1000.1,
                    ..ToneStats::default()
                }),
                ..SoundStats::default()
            },
            ..HostReport::default()
        }
    }

    #[test]
    fn a_host_that_showed_nothing_fails_everything() {
        for page in [BuiltIn::Numbered, BuiltIn::Tone, BuiltIn::Clip1080] {
            let host = HostReport::default();
            let all = page.judge(&cfg(page), &host, Need::Works);
            assert!(all.iter().all(|f| !f.ok), "{all:?}");
        }
    }

    #[test]
    fn a_lost_or_late_picture_is_not_smooth() {
        let good = pictures(Numbers {
            read: 1200,
            repeated: 600,
            ..Numbers::default()
        });
        assert_eq!(failed(BuiltIn::Numbered, &good, Need::Smooth), [""; 0]);
        let bad = pictures(Numbers {
            read: 595,
            lost: 5,
            new_late: 4,
            new_ms: Spread::default(),
            ..Numbers::default()
        });
        assert_eq!(failed(BuiltIn::Numbered, &bad, Need::Works), [""; 0]);
        assert_eq!(
            failed(BuiltIn::Numbered, &bad, Need::Smooth),
            ["no picture is lost", "no new picture is late"]
        );
    }

    #[test]
    fn a_large_clip_belongs_on_the_graphics_card() {
        assert_eq!(
            failed(BuiltIn::Clip1080, &played(true, 0), Need::Smooth),
            [""; 0]
        );
        let soft = played(false, 3);
        assert_eq!(failed(BuiltIn::Clip1080, &soft, Need::Works), [""; 0]);
        assert_eq!(
            failed(BuiltIn::Clip1080, &soft, Need::Smooth),
            ["no frame is dropped", "the graphics card decodes"]
        );
        assert_eq!(
            failed(BuiltIn::Clip, &soft, Need::Smooth),
            ["no frame is dropped"]
        );
    }

    #[test]
    fn a_broken_sine_fails() {
        let mut host = played(true, 0);
        host.sound.seconds = 9.9;
        assert_eq!(failed(BuiltIn::Tone, &host, Need::Smooth), [""; 0]);
        if let Some(t) = &mut host.sound.tone {
            t.breaks = 1;
        }
        assert_eq!(
            failed(BuiltIn::Tone, &host, Need::Works),
            ["the sine is whole"]
        );
    }

    #[test]
    fn a_page_is_named_as_on_the_command_line() {
        for (name, page) in [
            ("numbered", BuiltIn::Numbered),
            ("clip-2160", BuiltIn::Clip2160),
        ] {
            assert_eq!(
                serde_json::from_value::<BuiltIn>(json!(name)).unwrap(),
                page
            );
        }
    }
}
