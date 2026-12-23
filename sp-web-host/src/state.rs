//! What CEF's callbacks (on its own threads) share with the trial (on the
//! main thread).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cef::{Browser, Registration};
use serde_json::Value;
use sp_web_trial::config::TrialConfig;
use sp_web_trial::events::{EVENTS_FILE, Event, EventLog, Line};
use sp_web_trial::frames::Paint;
use sp_web_trial::media::Players;
use sp_web_trial::report::{Click, Rgb};
use sp_web_trial::tone::SoundMeter;

const MAX_PROBLEMS: usize = 100;
/// Pages and frames whose media is remembered.
const MAX_MEDIA: usize = 200;
/// Pictures remembered: 6 hours at 60 a second.
const MAX_PAINTS: usize = 6 * 60 * 60 * 60;

/// What the trial wants from the next picture.
#[derive(Debug, Clone, Copy)]
pub enum Want {
    Pixel {
        x: i32,
        y: i32,
    },
    /// The first picture whose pixel is no longer `before`.
    Change {
        x: i32,
        y: i32,
        before: Rgb,
    },
    Whole,
}

#[derive(Debug)]
pub enum Got {
    Pixel {
        colour: Rgb,
        at: Instant,
    },
    /// Tightly packed BGRA, `width * height * 4`.
    Whole {
        bgra: Vec<u8>,
        width: u32,
        height: u32,
    },
}

/// What the script itself collected.
#[derive(Default)]
pub struct Script {
    pub clicks: Vec<Click>,
    pub probes: BTreeMap<String, Rgb>,
    pub snapshots: Vec<String>,
}

#[derive(Default)]
pub struct State {
    pub ready: bool,
    pub browser: Option<Browser>,
    /// The trial is over: what stops now was meant to.
    pub closing: bool,
    pub closed: bool,
    /// The main page, or a later address, could not be loaded.
    pub load_failed: bool,
    /// Loads of the main page that ended, well or not.
    pub loads: u64,
    pub renderer_crashes: u64,
    /// The page's process is gone and nobody has loaded the page again.
    pub needs_reload: bool,
    pub cookies_flushed: u64,
    pub paints: Vec<Paint>,
    pub memory_pictures: u64,
    pub texture_pictures: u64,
    pub popup_pictures: u64,
    pub texture_copy_ms: Vec<f64>,
    pub texture_adapter: Option<String>,
    pub wants: HashMap<u64, Want>,
    pub got: HashMap<u64, Got>,
    pub media: BTreeMap<String, Value>,
    pub players: Players,
    /// Dropped with the browser: it ends the DevTools messages.
    pub players_watch: Option<Registration>,
    pub refused: BTreeMap<String, u64>,
    pub problems: Vec<String>,
    pub script: Script,
}

pub struct Shared {
    pub cfg: TrialConfig,
    pub sandbox: bool,
    pub api_hash: String,
    pub started: Instant,
    /// Its own lock: the sound callback never waits for a picture.
    sound: Mutex<SoundMeter>,
    log: EventLog,
    state: Mutex<State>,
    changed: Condvar,
}

/// A panic in one callback must not take the report with it.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub fn new(cfg: TrialConfig, sandbox: bool, api_hash: String) -> Result<Self, String> {
        Ok(Self {
            log: EventLog::create(&cfg.out_dir.join(EVENTS_FILE))?,
            sound: Mutex::new(SoundMeter::new(cfg.tone_hz)),
            cfg,
            sandbox,
            api_hash,
            started: Instant::now(),
            state: Mutex::default(),
            changed: Condvar::new(),
        })
    }

    pub fn at_us(&self, at: Instant) -> u64 {
        at.duration_since(self.started).as_micros() as u64
    }

    /// Change the state and wake the trial.
    pub fn change<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let result = f(&mut lock(&self.state));
        self.changed.notify_all();
        result
    }

    /// Wait until `f` gives something, at most until `deadline`.
    pub fn wait_until<T>(
        &self,
        deadline: Instant,
        mut f: impl FnMut(&mut State) -> Option<T>,
    ) -> Option<T> {
        let mut state = lock(&self.state);
        loop {
            if let Some(v) = f(&mut state) {
                return Some(v);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    pub fn wait<T>(&self, time: Duration, f: impl FnMut(&mut State) -> Option<T>) -> Option<T> {
        self.wait_until(Instant::now() + time, f)
    }

    pub fn browser(&self) -> Option<Browser> {
        lock(&self.state).browser.clone()
    }

    pub fn event(&self, event: Event) {
        let line = Line {
            at_ms: self.at_us(Instant::now()) / 1000,
            event,
        };
        if let Err(e) = self.log.write(&line) {
            self.change(|s| s.add_problem(e));
        }
    }

    /// Something went wrong that the report must show.
    pub fn problem(&self, text: String) {
        self.change(|s| s.add_problem(text.clone()));
        self.event(Event::Problem { text });
    }

    /// The page asked for something it does not get.
    pub fn refuse(&self, what: &str) {
        self.change(|s| *s.refused.entry(what.to_string()).or_default() += 1);
        self.event(Event::Refused {
            what: what.to_string(),
        });
    }

    pub fn sound(&self) -> MutexGuard<'_, SoundMeter> {
        lock(&self.sound)
    }
}

impl State {
    fn add_problem(&mut self, text: String) {
        if self.problems.len() < MAX_PROBLEMS && !self.problems.contains(&text) {
            self.problems.push(text);
        }
    }

    pub fn add_paint(&mut self, paint: Paint) {
        if self.paints.len() < MAX_PAINTS {
            self.paints.push(paint);
        }
    }

    pub fn add_media(&mut self, page: String, report: Value) {
        if self.media.len() < MAX_MEDIA || self.media.contains_key(&page) {
            self.media.insert(page, report);
        }
    }
}
