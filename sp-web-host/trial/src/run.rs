//! Start one host in its job, watch it from outside, and write the report.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sp_web::roles::ProcessInfo;

use crate::config::{CONFIG_SWITCH, TrialConfig};
use crate::events::{self, EVENTS_FILE, Event};
use crate::judge::{Finding, Need};
use crate::report::{
    End, HOST_REPORT, HostReport, REPORT, Socket, SoundSession, TrialReport, Watch, WindowInfo,
    read_json, write_json,
};
use crate::win::job::{self, Contained, Limits};
use crate::win::sound::SoundWatch;
use crate::win::{own, processes, sockets, token, windows_of};

/// Between two looks at the windows and processes.
const LOOK: Duration = Duration::from_millis(100);
/// Sound sessions and sockets are asked for on every tenth look.
const SLOW_LOOK: u64 = 10;
/// What a trial may take on top of its own duration: the start (30 s for CEF,
/// 30 s for the browser, 60 s for the page) and the end.
const EXTRA: Duration = Duration::from_secs(150);
/// How long the children get to end after the host.
const LEFT_BEHIND: Duration = Duration::from_secs(5);
const MAX_ERRORS: usize = 50;
/// What the host and its children print, for example the text of a panic.
pub const HOST_LOG: &str = "host.log";
/// How much of its end goes into the report.
const TAIL: usize = 8 * 1024;

/// Kill something, this long after the page loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kill {
    Renderer(Duration),
    Host(Duration),
}

pub struct Options {
    /// `sp-web-host.exe` in the CEF folder.
    pub host: PathBuf,
    pub below_normal: bool,
    pub memory_mb: usize,
    pub kill: Option<Kill>,
    /// How strictly a built-in page is judged.
    pub need: Need,
}

/// Everything seen so far, without repeats.
#[derive(Default)]
struct Seen {
    watch: Watch,
    processes: BTreeMap<u32, ProcessInfo>,
    windows: BTreeSet<WindowInfo>,
    sessions: BTreeSet<SoundSession>,
    sockets: BTreeSet<Socket>,
}

impl Seen {
    fn note<T>(&mut self, result: Result<T, String>) -> Option<T> {
        match result {
            Ok(v) => Some(v),
            Err(e) => {
                if self.watch.errors.len() < MAX_ERRORS && !self.watch.errors.contains(&e) {
                    self.watch.errors.push(e);
                }
                None
            }
        }
    }

    fn look(&mut self, host: &Contained, sound: &SoundWatch) {
        let Some(pids) = self.note(host.processes()) else {
            return;
        };
        let slow = self.watch.looks.is_multiple_of(SLOW_LOOK);
        self.watch.looks += 1;
        for &pid in &pids {
            // Chromium lowers a child's token and priority after its start:
            // the last look counts. One that ended meanwhile is no error.
            if (slow || !self.processes.contains_key(&pid))
                && let Ok(p) = processes::describe(pid)
            {
                self.processes.insert(pid, p);
            }
        }
        if let Some((visible, hidden)) = self.note(windows_of::find(&pids)) {
            self.windows.extend(visible);
            self.watch.hidden_windows = self.watch.hidden_windows.max(hidden);
        }
        if !slow {
            return;
        }
        if let Some((devices, sessions)) = self.note(sound.look(&pids)) {
            self.watch.sound_devices = devices;
            self.sessions.extend(sessions);
        }
        if let Some(found) = self.note(sockets::find(&pids)) {
            for (kind, local, pid) in found {
                let role = self.processes.get(&pid).map(|p| p.role.clone());
                self.sockets.insert(Socket {
                    kind: kind.to_string(),
                    local,
                    role: role.unwrap_or_default(),
                });
            }
        }
        if let Some(s) = self.note(host.processor_seconds()) {
            self.watch.processor_seconds = s;
        }
        if let Some(mb) = self.note(host.peak_memory_mb()) {
            self.watch.peak_memory_mb = mb;
        }
    }

    fn finish(mut self) -> Watch {
        self.watch.processes = self.processes.into_values().collect();
        self.watch.visible_windows = self.windows.into_iter().collect();
        self.watch.sound_sessions = self.sessions.into_iter().collect();
        self.watch.sockets = self.sockets.into_iter().collect();
        self.watch
    }
}

fn loaded(events: &Path) -> Result<bool, String> {
    let lines = events::read(events)?;
    Ok(lines
        .iter()
        .any(|l| matches!(l.event, Event::Loaded { .. })))
}

fn kill_renderers(host: &Contained) -> Result<(), String> {
    let mut killed = 0;
    for pid in host.processes()? {
        if processes::describe(pid).is_ok_and(|p| p.role == "renderer") {
            processes::kill(pid)?;
            killed += 1;
        }
    }
    if killed == 0 {
        return Err("there is no renderer to kill".to_string());
    }
    Ok(())
}

fn tail(log: &Path) -> Result<String, String> {
    let bytes = std::fs::read(log).map_err(|e| format!("reading {}: {e}", log.display()))?;
    let end = &bytes[bytes.len().saturating_sub(TAIL)..];
    Ok(String::from_utf8_lossy(end).trim().to_string())
}

fn judged(cfg: &TrialConfig, host: Option<&HostReport>, need: Need) -> Vec<Finding> {
    match (cfg.page, host) {
        (None, _) => Vec::new(),
        (Some(page), Some(host)) => page.judge(cfg, host, need),
        (Some(_), None) => vec![Finding {
            what: "the host reports".to_string(),
            ok: false,
            seen: "no report".to_string(),
        }],
    }
}

/// Files of an earlier trial must not pass for this one's.
fn clear(out_dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(out_dir).map_err(|e| format!("making {}: {e}", out_dir.display()))?;
    for name in [EVENTS_FILE, HOST_REPORT, REPORT] {
        let file = out_dir.join(name);
        if file.exists() {
            std::fs::remove_file(&file).map_err(|e| format!("removing {}: {e}", file.display()))?;
        }
    }
    Ok(())
}

/// Run one trial to its end. The report is written to `<out>/report.json`.
pub fn run(cfg: &TrialConfig, options: &Options) -> Result<TrialReport, String> {
    let mut cfg = cfg.clone();
    cfg.reach.own = own::addresses()?;
    let cfg = &cfg;
    clear(&cfg.out_dir)?;
    std::fs::create_dir_all(&cfg.profile_dir)
        .map_err(|e| format!("making {}: {e}", cfg.profile_dir.display()))?;
    let plain = token::plain()?;
    if let Some(plain) = &plain {
        plain.allow(&cfg.out_dir)?;
        plain.allow(&cfg.profile_dir)?;
    }
    let config_file = cfg.out_dir.join("config.json");
    cfg.save(&config_file)?;
    let sound = SoundWatch::new()?;
    let output = cfg.out_dir.join(HOST_LOG);
    let host = job::start(
        &options.host,
        &format!("--{CONFIG_SWITCH}={}", config_file.display()),
        &Limits {
            below_normal: options.below_normal,
            memory_mb: options.memory_mb,
            processor_percent: None,
        },
        plain.as_ref(),
        &output,
    )?;
    let events_file = cfg.out_dir.join(EVENTS_FILE);
    let deadline = Instant::now() + Duration::from_millis(cfg.duration_ms) + EXTRA;
    let mut seen = Seen::default();
    let mut kill = options.kill;
    let mut loaded_at: Option<Instant> = None;
    let end = loop {
        if let Some(code) = host.wait(LOOK)? {
            break End::Exited(code);
        }
        seen.look(&host, &sound);
        if Instant::now() > deadline {
            host.kill_all()?;
            break End::Overrun;
        }
        let Some(what) = kill else { continue };
        if loaded_at.is_none() && loaded(&events_file)? {
            loaded_at = Some(Instant::now());
        }
        let Some(since) = loaded_at.map(|t| t.elapsed()) else {
            continue;
        };
        match what {
            Kill::Renderer(after) if since >= after => {
                kill_renderers(&host)?;
                kill = None;
            }
            Kill::Host(after) if since >= after => {
                host.kill()?;
                break End::Killed;
            }
            Kill::Renderer(_) | Kill::Host(_) => {}
        }
    };
    let ended = Instant::now();
    let mut left_behind = host.processes()?.len();
    while left_behind > 0 && ended.elapsed() < LEFT_BEHIND {
        std::thread::sleep(LOOK);
        left_behind = host.processes()?.len();
    }
    drop(host);
    let host_report = cfg.out_dir.join(HOST_REPORT);
    let measured = host_report
        .is_file()
        .then(|| read_json::<HostReport>(&host_report))
        .transpose()?;
    let report = TrialReport {
        config: cfg.clone(),
        end,
        findings: judged(cfg, measured.as_ref(), options.need),
        host: measured,
        watch: seen.finish(),
        left_behind,
        said: tail(&output)?,
    };
    write_json(&cfg.out_dir.join(REPORT), &report)?;
    if let (Some(what), End::Exited(code)) = (kill, &report.end) {
        return Err(format!(
            "the host ended with code {code} before {what:?} could happen"
        ));
    }
    Ok(report)
}
