//! What one trial does. `sp-web-trial` writes it as a JSON file and starts
//! the host with `--sp-trial-config=<file>`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The host's command line switch that names the config file.
pub const CONFIG_SWITCH: &str = "sp-trial-config";
/// The longest trial: 6 hours.
pub const MAX_DURATION_MS: u64 = 6 * 60 * 60 * 1000;
const MAX_STEPS: usize = 10_000;

/// Who starts a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Clock {
    /// CEF's own timer at `fps`.
    Timer,
    /// Our clock: one `SendExternalBeginFrame` per period.
    External,
}

/// How CEF hands a picture over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Picture {
    /// A BGRA buffer in memory (`OnPaint`).
    Memory,
    /// A shared Direct3D 11 texture (`OnAcceleratedPaint`).
    Texture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gpu {
    /// Chromium's own choice.
    Auto,
    /// Direct3D 11 on Windows' software adapter (WARP).
    Warp,
    /// No GPU process work: Chromium's software compositor.
    Off,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextVia {
    /// Finished text, as from an IME (the dashboard's way).
    #[default]
    Commit,
    /// One character event per UTF-16 unit.
    Keys,
}

/// One thing the script does. Coordinates are page pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Action {
    /// A left click. The time until the pixel at `watch` (default: the click's
    /// own place) changes its colour is measured.
    Click {
        x: i32,
        y: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        watch: Option<(i32, i32)>,
    },
    Text {
        text: String,
        #[serde(default)]
        via: TextVia,
    },
    /// A key pressed and released, by its Windows virtual key code.
    Key {
        code: i32,
    },
    Wheel {
        x: i32,
        y: i32,
        dy: i32,
    },
    /// Read one pixel's colour into the report.
    Probe {
        name: String,
        x: i32,
        y: i32,
    },
    /// Save the picture as `<name>.png`.
    Snapshot {
        name: String,
    },
    Navigate {
        url: String,
    },
    Reload,
    /// Write the cookies to disk now.
    FlushCookies,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// Milliseconds after the page's first load ended.
    pub at_ms: u64,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrialConfig {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// How long the trial runs after the page's first load ended.
    pub duration_ms: u64,
    pub clock: Clock,
    pub picture: Picture,
    pub gpu: Gpu,
    /// Let Chromium open the PC's sound device. Off: it gets no device at
    /// all, and the page's sound exists only in the host's callback.
    pub sound_device: bool,
    /// Give the PC an invented camera and microphone: a page is asked about
    /// (and refused) them only where some exist.
    pub fake_camera: bool,
    /// The page draws picture numbers (`frames::decode_code`).
    pub numbered: bool,
    /// The page plays a steady sine of this frequency.
    pub tone_hz: Option<f64>,
    pub steps: Vec<Step>,
    pub out_dir: PathBuf,
    pub profile_dir: PathBuf,
}

impl TrialConfig {
    /// A page for `duration_ms`, everything else at its default.
    pub fn new(url: &str, duration_ms: u64, out_dir: &Path, profile_dir: &Path) -> Self {
        Self {
            url: url.to_string(),
            width: 1920,
            height: 1080,
            fps: 60,
            duration_ms,
            clock: Clock::Timer,
            picture: Picture::Memory,
            gpu: Gpu::Auto,
            sound_device: false,
            fake_camera: false,
            numbered: false,
            tone_hz: None,
            steps: Vec::new(),
            out_dir: out_dir.to_path_buf(),
            profile_dir: profile_dir.to_path_buf(),
        }
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("reading the trial's config {}: {e}", path.display()))?;
        let cfg: Self = serde_json::from_str(&text)
            .map_err(|e| format!("the trial's config {}: {e}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        crate::report::write_json(path, self)
    }

    pub fn validate(&self) -> Result<(), String> {
        web_address(&self.url)?;
        in_range("width", self.width, 16, 3840)?;
        in_range("height", self.height, 16, 2160)?;
        in_range("fps", self.fps, 1, 60)?;
        if self.duration_ms == 0 || self.duration_ms > MAX_DURATION_MS {
            return Err(format!("the duration is 1..={MAX_DURATION_MS} ms"));
        }
        // CEF refuses a profile folder that is not absolute.
        if !self.out_dir.is_absolute() || !self.profile_dir.is_absolute() {
            return Err("the output and profile folders must be absolute paths".into());
        }
        if self.steps.len() > MAX_STEPS {
            return Err(format!("a script has at most {MAX_STEPS} steps"));
        }
        for (i, step) in self.steps.iter().enumerate() {
            self.check_step(step)
                .map_err(|e| format!("script step {}: {e}", i + 1))?;
        }
        Ok(())
    }

    fn check_step(&self, step: &Step) -> Result<(), String> {
        if step.at_ms > self.duration_ms {
            return Err(format!(
                "it is at {} ms, after the trial's end at {} ms",
                step.at_ms, self.duration_ms
            ));
        }
        match &step.action {
            Action::Click { x, y, watch } => {
                self.inside(*x, *y)?;
                watch.map_or(Ok(()), |(x, y)| self.inside(x, y))
            }
            Action::Wheel { x, y, .. } => self.inside(*x, *y),
            Action::Probe { name, x, y } => {
                file_name(name)?;
                self.inside(*x, *y)
            }
            Action::Snapshot { name } => file_name(name),
            Action::Navigate { url } => web_address(url),
            Action::Text { .. } | Action::Key { .. } | Action::Reload | Action::FlushCookies => {
                Ok(())
            }
        }
    }

    fn inside(&self, x: i32, y: i32) -> Result<(), String> {
        let ok = |v: i32, size: u32| u32::try_from(v).is_ok_and(|v| v < size);
        if ok(x, self.width) && ok(y, self.height) {
            Ok(())
        } else {
            Err(format!(
                "{x},{y} is outside the page ({}x{})",
                self.width, self.height
            ))
        }
    }

    /// The script in the order it runs.
    pub fn ordered_steps(&self) -> Vec<Step> {
        let mut steps = self.steps.clone();
        steps.sort_by_key(|s| s.at_ms);
        steps
    }
}

/// Only `http` and `https`: no `file:`, `chrome:` or `javascript:`.
pub fn web_address(url: &str) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    match rest {
        Some(rest) if !rest.is_empty() && !rest.starts_with('/') => Ok(()),
        _ => Err(format!("not an http or https address: {url}")),
    }
}

/// A name that is safe as a file name in the output folder.
fn file_name(name: &str) -> Result<(), String> {
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if (1..=40).contains(&name.len()) && name.chars().all(ok) {
        Ok(())
    } else {
        Err(format!(
            "the name '{name}' must be 1 to 40 letters, digits, '-' or '_'"
        ))
    }
}

fn in_range(what: &str, v: u32, min: u32, max: u32) -> Result<(), String> {
    if (min..=max).contains(&v) {
        Ok(())
    } else {
        Err(format!("{what} is {v}, not {min}..={max}"))
    }
}

/// `1920x1080`.
pub fn parse_size(text: &str) -> Result<(u32, u32), String> {
    text.split_once('x')
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .ok_or_else(|| format!("a size looks like 1920x1080, not '{text}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> TrialConfig {
        let dir = std::env::temp_dir();
        TrialConfig::new("http://127.0.0.1:1/a", 1000, &dir, &dir.join("p"))
    }

    fn with(action: Action) -> Result<(), String> {
        let mut c = cfg();
        c.steps = vec![Step { at_ms: 0, action }];
        c.validate()
    }

    #[test]
    fn a_script_reads_as_people_write_it() {
        let steps: Vec<Step> = serde_json::from_str(
            r#"[{"at_ms":500,"do":"click","x":10,"y":20},
                {"at_ms":900,"do":"text","text":"ľščťžýáíé"},
                {"at_ms":950,"do":"text","text":"a","via":"keys"},
                {"at_ms":990,"do":"flush_cookies"}]"#,
        )
        .unwrap();
        assert_eq!(
            steps[0].action,
            Action::Click {
                x: 10,
                y: 20,
                watch: None
            }
        );
        assert_eq!(
            steps[1].action,
            Action::Text {
                text: "ľščťžýáíé".into(),
                via: TextVia::Commit
            }
        );
        assert_eq!(steps[3].action, Action::FlushCookies);
    }

    #[test]
    fn a_saved_config_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.json");
        let mut c = cfg();
        c.tone_hz = Some(1000.0);
        c.steps = vec![Step {
            at_ms: 7,
            action: Action::Reload,
        }];
        c.save(&path).unwrap();
        assert_eq!(TrialConfig::load(&path).unwrap(), c);
    }

    #[test]
    fn only_web_addresses_are_opened() {
        for ok in ["http://a", "https://a/b", "HTTPS://A"] {
            assert!(web_address(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "http://",
            "https:///x",
            "file:///c:/x",
            "chrome://crash",
            "a.sk",
        ] {
            assert!(web_address(bad).is_err(), "{bad}");
        }
        assert!(
            with(Action::Navigate {
                url: "file:///c:/x".into()
            })
            .is_err()
        );
    }

    #[test]
    fn a_step_stays_inside_the_page_and_the_trial() {
        let click = |x, y| Action::Click { x, y, watch: None };
        assert!(with(click(1919, 1079)).is_ok());
        assert!(with(click(1920, 0)).is_err());
        assert!(with(click(0, 1080)).is_err());
        assert!(with(click(-1, 0)).is_err());
        assert!(
            with(Action::Click {
                x: 0,
                y: 0,
                watch: Some((0, 1080))
            })
            .is_err()
        );
        let mut c = cfg();
        c.steps = vec![Step {
            at_ms: 1001,
            action: Action::Reload,
        }];
        assert!(c.validate().unwrap_err().contains("step 1"));
    }

    #[test]
    fn a_picture_name_cannot_leave_the_folder() {
        for bad in ["", "../x", "a.b", "c:x", &"a".repeat(41)] {
            assert!(
                with(Action::Snapshot { name: bad.into() }).is_err(),
                "{bad}"
            );
        }
        assert!(
            with(Action::Snapshot {
                name: "after_click-1".into()
            })
            .is_ok()
        );
    }

    #[test]
    fn sizes_rates_and_lengths_are_bounded() {
        let bad = |f: fn(&mut TrialConfig)| {
            let mut c = cfg();
            f(&mut c);
            c.validate().is_err()
        };
        assert!(bad(|c| c.width = 3841));
        assert!(bad(|c| c.height = 15));
        assert!(bad(|c| c.fps = 61));
        assert!(bad(|c| c.duration_ms = 0));
        assert!(bad(|c| c.duration_ms = MAX_DURATION_MS + 1));
        assert!(bad(|c| c.out_dir = "relative".into()));
        assert_eq!(parse_size("1280x720"), Ok((1280, 720)));
        assert!(parse_size("1280").is_err());
    }

    #[test]
    fn steps_run_in_time_order() {
        let mut c = cfg();
        c.steps = vec![
            Step {
                at_ms: 9,
                action: Action::Reload,
            },
            Step {
                at_ms: 3,
                action: Action::FlushCookies,
            },
        ];
        assert_eq!(c.ordered_steps()[0].at_ms, 3);
    }
}
