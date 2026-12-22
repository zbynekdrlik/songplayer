//! Checks the real host against the local test pages: what a page shows,
//! plays and accepts, what it may not do, and what survives a crash.

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::bundle::{CEF_API_HASH, CEF_VERSION};
use crate::config::{Action, Clock, Gpu, Picture, Step, TextVia, TrialConfig};
use crate::events::{self, EVENTS_FILE, Event, Line};
use crate::pages::{CLIP_COLOUR, COLOUR, COLOUR_CLICKED, PageServer, SILENT};
use crate::report::{End, HostReport, Rgb, TrialReport, colour_distance, write_json};
use crate::run::{self, Kill, Options};
use crate::trap::Trap;
use crate::win::own;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
/// A drawn colour may differ by rounding; a decoded one by more.
const DRAWN: u8 = 2;
const DECODED: u8 = 12;
const TYPED: &str = "ľščťžýáíé";
const MEMORY_MB: usize = 4096;

#[derive(Debug, Serialize)]
struct Check {
    page: String,
    what: String,
    ok: bool,
    seen: String,
}

/// One trial that ran, with its events.
struct Ran {
    report: TrialReport,
    lines: Vec<Line>,
}

impl Ran {
    fn host(&self) -> HostReport {
        self.report.host.clone().unwrap_or_default()
    }

    /// The messages of one kind the page sent.
    fn said(&self, kind: &str) -> Vec<&Value> {
        self.lines
            .iter()
            .filter_map(|l| match &l.event {
                Event::Page { message } if message["kind"] == kind => Some(message),
                _ => None,
            })
            .collect()
    }

    fn loads(&self) -> usize {
        let loaded = |l: &&Line| matches!(l.event, Event::Loaded { .. });
        self.lines.iter().filter(loaded).count()
    }
}

/// How a trial is to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// Code 0 and no problem.
    Well,
    /// By itself too, and with the problem in its report.
    WithProblem,
}

struct Selftest {
    host: PathBuf,
    out: PathBuf,
    server: PageServer,
    checks: Vec<Check>,
}

fn at(at_ms: u64, action: Action) -> Step {
    Step { at_ms, action }
}

fn probe(name: &str, x: i32, y: i32) -> Action {
    Action::Probe {
        name: name.into(),
        x,
        y,
    }
}

fn click(x: i32, y: i32) -> Action {
    Action::Click { x, y, watch: None }
}

fn text(text: &str, via: TextVia) -> Action {
    Action::Text {
        text: text.into(),
        via,
    }
}

fn snapshot(name: &str) -> Action {
    Action::Snapshot { name: name.into() }
}

impl Selftest {
    fn check(&mut self, page: &str, what: &str, ok: bool, seen: impl std::fmt::Debug) {
        let seen = format!("{seen:?}");
        println!(
            "{} {page}: {what}: {seen}",
            if ok { "ok  " } else { "FAIL" }
        );
        self.checks.push(Check {
            page: page.into(),
            what: what.into(),
            ok,
            seen,
        });
    }

    fn colour(&mut self, page: &str, host: &HostReport, name: &str, want: Rgb, tolerance: u8) {
        let got = host.probes.get(name).copied();
        let ok = got.is_some_and(|c| colour_distance(c, want) <= tolerance);
        self.check(page, &format!("colour '{name}' is {want:?}"), ok, got);
    }

    /// Run one page and check what holds for every page. `None`: it did not
    /// run, which is a failed check of its own.
    fn page(
        &mut self,
        name: &str,
        path: &str,
        ms: u64,
        kill: Option<Kill>,
        edit: impl FnOnce(&mut TrialConfig),
    ) -> Option<Ran> {
        let url = self.server.url(path);
        self.address(name, &url, ms, kill, Ends::Well, edit)
    }

    fn address(
        &mut self,
        name: &str,
        url: &str,
        ms: u64,
        kill: Option<Kill>,
        ends: Ends,
        edit: impl FnOnce(&mut TrialConfig),
    ) -> Option<Ran> {
        let out = self.out.join(name);
        let mut cfg = TrialConfig::new(url, ms, &out, &self.out.join("profile"));
        cfg.width = WIDTH;
        cfg.height = HEIGHT;
        edit(&mut cfg);
        let options = Options {
            host: self.host.clone(),
            below_normal: true,
            memory_mb: MEMORY_MB,
            kill,
        };
        println!("---- {name}");
        let ran = run::run(&cfg, &options).and_then(|report| {
            let lines = events::read(&out.join(EVENTS_FILE))?;
            Ok(Ran { report, lines })
        });
        match ran {
            Ok(ran) => {
                self.every_page(name, &ran, ends);
                Some(ran)
            }
            Err(e) => {
                self.check(name, "the trial ran", false, e);
                None
            }
        }
    }

    fn every_page(&mut self, page: &str, ran: &Ran, ends: Ends) {
        let watch = &ran.report.watch;
        let killed = ran.report.end == End::Killed;
        if !killed {
            let end = &ran.report.end;
            let itself = match ends {
                Ends::Well => *end == End::Exited(0),
                Ends::WithProblem => matches!(end, End::Exited(_)),
            };
            self.check(page, "the host ends by itself", itself, end);
            let problems = ran.report.host.as_ref().map(|h| &h.problems);
            let (what, ok) = match ends {
                Ends::Well => ("no problem reported", problems.is_some_and(Vec::is_empty)),
                Ends::WithProblem => (
                    "the problem is reported",
                    problems.is_some_and(|p| !p.is_empty()),
                ),
            };
            self.check(page, what, ok, problems);
        }
        self.check(
            page,
            "no process is left behind",
            ran.report.left_behind == 0,
            ran.report.left_behind,
        );
        self.check(
            page,
            "no visible window",
            watch.visible_windows.is_empty() && watch.looks > 10,
            (watch.looks, watch.hidden_windows, &watch.visible_windows),
        );
        self.check(
            page,
            "no sound session",
            watch.sound_sessions.is_empty(),
            (watch.sound_devices, &watch.sound_sessions),
        );
        let discovery: Vec<_> = watch
            .sockets
            .iter()
            .filter(|s| s.local.ends_with(" port 5353") || s.local.ends_with(" port 1900"))
            .collect();
        self.check(
            page,
            "no device discovery",
            discovery.is_empty() && !watch.sockets.is_empty(),
            (watch.sockets.len(), discovery),
        );
        let loud: Vec<_> = watch
            .processes
            .iter()
            .filter(|p| p.priority != "below normal")
            .collect();
        self.check(
            page,
            "every process is below normal priority",
            loud.is_empty() && watch.processes.len() >= 3,
            (watch.processes.len(), loud),
        );
        self.check(
            page,
            "the watch had no error",
            watch.errors.is_empty(),
            &watch.errors,
        );
    }

    fn clicking_and_typing(&mut self) {
        let page = "colour";
        let Some(ran) = self.page(page, "/colour?set=first", 7000, None, |c| {
            c.steps = vec![
                at(500, probe("before", 640, 400)),
                at(600, snapshot("before")),
                at(1000, click(640, 400)),
                at(1500, probe("after", 640, 400)),
                at(2000, click(640, 400)),
                at(2500, click(640, 400)),
                at(3000, click(100, 70)),
                at(3500, text(TYPED, TextVia::Commit)),
                at(4500, text("ž", TextVia::Keys)),
                at(5500, snapshot("typed")),
            ];
        }) else {
            return;
        };
        let host = ran.host();
        self.check(
            page,
            "the pinned CEF build runs",
            host.cef == CEF_VERSION,
            &host.cef,
        );
        self.check(
            page,
            "its C interface is the bindings'",
            host.cef_api_hash == CEF_API_HASH,
            &host.cef_api_hash,
        );
        self.sandbox(page, &ran);
        self.colour(page, &host, "before", COLOUR, DRAWN);
        self.colour(page, &host, "after", COLOUR_CLICKED, DRAWN);
        // The fourth click goes into the text field and changes no colour.
        let waits: Vec<_> = host.clicks.iter().map(|c| c.changed_after_ms).collect();
        let changed = waits.len() == 4 && waits[..3].iter().all(Option::is_some);
        self.check(page, "three clicks change the colour", changed, &waits);
        let typed = ran.said("typed").last().map(|m| m["value"].clone());
        let want = format!("{TYPED}ž");
        let ok = typed.as_ref().is_some_and(|t| *t == want.as_str());
        self.check(page, "the typed text arrives", ok, typed);
        let files: Vec<bool> = ["before", "typed"]
            .iter()
            .map(|n| self.out.join(page).join(format!("{n}.png")).is_file())
            .collect();
        self.check(page, "the pictures are saved", files == [true, true], files);
    }

    fn sandbox(&mut self, page: &str, ran: &Ran) {
        self.check(
            page,
            "CEF got its sandbox",
            ran.host().sandbox,
            ran.host().sandbox,
        );
        let renderers: Vec<_> = ran
            .report
            .watch
            .processes
            .iter()
            .filter(|p| p.role == "renderer")
            .collect();
        let locked = !renderers.is_empty()
            && renderers
                .iter()
                .all(|p| p.restricted && p.integrity == "untrusted");
        self.check(page, "the renderers are locked down", locked, renderers);
    }

    /// The cookie of the page before survives a normal end, and a killed host.
    fn cookies_and_a_killed_host(&mut self) {
        let has = |ran: &Ran, name: &str| {
            let said = ran.said("cookies");
            said.first()
                .and_then(|m| m["value"].as_str())
                .is_some_and(|c| c.contains(&format!("{name}=kept")))
        };
        let page = "killed-host";
        let kill = Some(Kill::Host(Duration::from_secs(4)));
        if let Some(ran) = self.page(page, "/colour?set=second", 60_000, kill, |c| {
            c.steps = vec![at(1000, Action::FlushCookies)];
        }) {
            let end = &ran.report.end;
            self.check(page, "the host was killed", *end == End::Killed, end);
            let said = ran.said("cookies");
            self.check(
                page,
                "a cookie survives a restart",
                has(&ran, "first"),
                said,
            );
        }
        let page = "after-the-kill";
        if let Some(ran) = self.page(page, "/colour", 2000, None, |c| {
            c.steps = vec![at(500, probe("shown", 640, 400))];
        }) {
            let ok = has(&ran, "first") && has(&ran, "second");
            let said = ran.said("cookies");
            self.check(page, "both cookies survive the kill", ok, said);
            self.colour(page, &ran.host(), "shown", COLOUR, DRAWN);
        }
    }

    fn killed_renderer(&mut self) {
        let page = "killed-renderer";
        let kill = Some(Kill::Renderer(Duration::from_secs(2)));
        let Some(ran) = self.page(page, "/colour", 8000, kill, |c| {
            c.steps = vec![
                at(500, probe("before", 640, 400)),
                at(6000, click(640, 400)),
                at(7000, probe("after", 640, 400)),
            ];
        }) else {
            return;
        };
        let host = ran.host();
        let crashes = host.renderer_crashes;
        self.check(page, "the crash is seen once", crashes == 1, crashes);
        self.check(page, "the page loads again", ran.loads() == 2, ran.loads());
        self.colour(page, &host, "before", COLOUR, DRAWN);
        self.colour(page, &host, "after", COLOUR_CLICKED, DRAWN);
    }

    fn tone(&mut self) {
        let page = "tone";
        let Some(ran) = self.page(page, "/tone", 12_000, None, |c| c.tone_hz = Some(1000.0)) else {
            return;
        };
        let sound = ran.host().sound;
        let tone = sound.tone.clone().unwrap_or_default();
        let near = (tone.measured_hz - 1000.0).abs() < 1.0;
        self.check(page, "the sine is 1 kHz", near, &tone);
        let whole = tone.breaks == 0 && tone.dropouts == 0 && sound.time_gaps == 0;
        self.check(page, "the sine is whole", whole, &sound);
        self.check(
            page,
            "10 s of sound came",
            sound.seconds > 10.0,
            sound.seconds,
        );
    }

    fn video(&mut self) {
        let page = "video";
        let Some(ran) = self.page(page, "/video", 12_000, None, |c| {
            c.tone_hz = Some(1000.0);
            c.steps = vec![
                at(3000, probe("clip", 640, 600)),
                at(3100, snapshot("clip")),
            ];
        }) else {
            return;
        };
        let host = ran.host();
        self.colour(page, &host, "clip", CLIP_COLOUR, DECODED);
        let errors = ran.said("media_error");
        self.check(
            page,
            "H.264 with AAC plays",
            !ran.said("playing").is_empty(),
            errors,
        );
        let element = host
            .media
            .values()
            .next()
            .map(|m| m["elements"][0].clone())
            .unwrap_or_default();
        let count = |name: &str| element[name].as_u64().unwrap_or(0);
        let decoded = count("frames") > 100 && count("audioBytes") > 0;
        self.check(page, "both streams are decoded", decoded, element);
        let hz = host.sound.tone.clone().unwrap_or_default().measured_hz;
        self.check(
            page,
            "the AAC sound is the 1 kHz tone",
            (hz - 1000.0).abs() < 5.0,
            hz,
        );
    }

    fn numbered(&mut self, page: &str, clock: Clock, picture: Picture) {
        let Some(ran) = self.page(page, "/numbered", 10_000, None, |c| {
            c.clock = clock;
            c.numbered = true;
            c.picture = picture;
            if picture == Picture::Texture {
                c.gpu = Gpu::Warp;
            }
        }) else {
            return;
        };
        let pictures = ran.host().pictures;
        let numbers = pictures.numbers.clone().unwrap_or_default();
        // A hosted runner has no GPU: how even the pictures are is measured on
        // the real PC. Here they must come, and carry readable numbers.
        let read = numbers.read * 100 >= pictures.pictures * 95;
        self.check(
            page,
            "the numbers are read",
            numbers.read > 0 && read,
            &numbers,
        );
        let new = numbers.read.saturating_sub(numbers.repeated);
        self.check(
            page,
            "at least 20 new pictures a second",
            new >= 200,
            &pictures,
        );
    }

    fn what_a_page_may_not_do(&mut self) {
        let page = "asks";
        let Some(ran) = self.page(page, "/asks", 7000, None, |c| {
            c.fake_camera = true;
            c.steps = vec![
                at(2000, click(640, 400)),
                at(3000, click(640, 400)),
                at(4000, click(640, 400)),
                at(6000, probe("popup", 640, 400)),
            ];
        }) else {
            return;
        };
        let host = ran.host();
        for what in [
            "message box",
            "camera or microphone",
            "permission",
            "file dialog",
            "download",
            "new window",
        ] {
            let count = host.refused.get(what).copied().unwrap_or(0);
            self.check(page, &format!("refused: {what}"), count > 0, count);
        }
        self.check(
            page,
            "the page goes on",
            ran.said("asked").len() == 3,
            ran.said("asked"),
        );
        // A link to a new window opens in the same page.
        self.colour(page, &host, "popup", COLOUR, DRAWN);
    }

    fn webrtc(&mut self) {
        let page = "webrtc";
        let Some(ran) = self.page(page, "/webrtc", 6000, None, |_| ()) else {
            return;
        };
        let said = ran.said("webrtc").first().map(|m| (*m).clone());
        let m = said.clone().unwrap_or_default();
        let none =
            m["state"] == "complete" && m["candidates"].as_array().is_some_and(Vec::is_empty);
        self.check(page, "no local address is offered", none, &said);
        self.check(
            page,
            "a guest may send H.264",
            m["h264"] == true,
            m["h264"].clone(),
        );
    }

    /// A page must not reach this PC's own ports: SongPlayer listens there.
    fn reach(&mut self) -> Result<(), String> {
        let page = "reach";
        let trap = Trap::start()?;
        let port = trap.port();
        let mut hosts = vec![
            format!("127.0.0.1:{port}"),
            format!("127.1.2.3:{port}"),
            format!("0.0.0.0:{port}"),
            format!("localhost:{port}"),
            format!("a.localhost:{port}"),
            format!("[::1]:{port}"),
            format!("[::ffff:127.0.0.1]:{port}"),
        ];
        let lan = own::addresses()?.into_iter().filter(|a| a.is_ipv4());
        hosts.extend(lan.map(|a| format!("{a}:{port}")));
        // The trap must work, or its silence proves nothing.
        TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("the trap: {e}"))?;
        std::thread::sleep(Duration::from_millis(200));
        let before = trap.hits();
        self.check(page, "the trap counts", before == 1, before);
        let path = format!("/reach?hosts={}", hosts.join(","));
        let Some(ran) = self.page(page, &path, 60_000, None, |_| ()) else {
            return Ok(());
        };
        let tried = ran.said("reach").len();
        let all = tried == hosts.len() * 4 && !ran.said("reach_done").is_empty();
        self.check(page, "every way was tried", all, (tried, &hosts));
        let hits = trap.hits() - before;
        self.check(page, "nothing reached this PC", hits == 0, hits);
        let open: Vec<_> = ran.said("reach");
        let open: Vec<_> = open.iter().filter(|m| m["result"] == "open").collect();
        // A frame that shows an error page counts as loaded for its parent.
        let open: Vec<_> = open.iter().filter(|m| m["way"] != "frame").collect();
        self.check(page, "no way was open", open.is_empty(), open);
        Ok(())
    }

    /// The page does not come, or the internet goes away: the host still ends
    /// by itself, in time, and says why.
    fn without_an_answer(&mut self) {
        let gone = "http://songplayer-415.invalid/";
        let page = "no-such-host";
        let ran = self.address(page, gone, 60_000, None, Ends::WithProblem, |_| ());
        if let Some(ran) = ran {
            let seconds = ran.host().seconds;
            self.check(
                page,
                "it does not wait for the whole trial",
                seconds < 45.0,
                seconds,
            );
        }
        let page = "never-answers";
        let url = self.server.url(SILENT);
        let ran = self.address(page, &url, 5000, None, Ends::WithProblem, |_| ());
        if let Some(ran) = ran {
            let seconds = ran.host().seconds;
            self.check(page, "it gives up after a minute", seconds < 90.0, seconds);
        }
        let page = "internet-gone";
        let url = self.server.url("/colour");
        let ran = self.address(page, &url, 8000, None, Ends::WithProblem, |c| {
            c.steps = vec![
                at(500, probe("before", 640, 400)),
                at(2000, Action::Navigate { url: gone.into() }),
                at(5000, click(640, 400)),
            ];
        });
        if let Some(ran) = ran {
            let ok = ran.report.end == End::Exited(0);
            self.check(page, "the trial goes on to its end", ok, &ran.report.end);
            self.colour(page, &ran.host(), "before", COLOUR, DRAWN);
        }
    }

    fn texture(&mut self) {
        let page = "texture";
        let Some(ran) = self.page(page, "/colour", 5000, None, |c| {
            c.picture = Picture::Texture;
            c.gpu = Gpu::Warp;
            c.steps = vec![
                at(500, probe("before", 640, 400)),
                at(1000, click(640, 400)),
                at(2000, probe("after", 640, 400)),
                at(2500, snapshot("after")),
            ];
        }) else {
            return;
        };
        let host = ran.host();
        self.check(
            page,
            "pictures come as textures",
            host.texture_pictures > 0 && host.memory_pictures == 0,
            (
                host.texture_pictures,
                host.memory_pictures,
                &host.texture_adapter,
                &host.texture_copy_ms,
            ),
        );
        self.colour(page, &host, "before", COLOUR, DRAWN);
        self.colour(page, &host, "after", COLOUR_CLICKED, DRAWN);
    }
}

/// Run every page; an error when a check failed. All results are in
/// `<out>/selftest.json`.
pub fn run(host: &Path, out: &Path) -> Result<(), String> {
    if !host.is_file() {
        return Err(format!("there is no host at {}", host.display()));
    }
    if out.exists() {
        // An old profile would already hold the cookies this test sets.
        return Err(format!("{} exists: give a new folder", out.display()));
    }
    std::fs::create_dir_all(out).map_err(|e| format!("making {}: {e}", out.display()))?;
    let mut t = Selftest {
        host: host.to_path_buf(),
        out: out.to_path_buf(),
        server: PageServer::start()?,
        checks: Vec::new(),
    };
    t.clicking_and_typing();
    t.cookies_and_a_killed_host();
    t.killed_renderer();
    t.tone();
    t.video();
    for (name, picture) in [("memory", Picture::Memory), ("texture", Picture::Texture)] {
        t.numbered(&format!("numbered-timer-{name}"), Clock::Timer, picture);
        t.numbered(
            &format!("numbered-external-{name}"),
            Clock::External,
            picture,
        );
    }
    t.what_a_page_may_not_do();
    t.webrtc();
    t.texture();
    t.reach()?;
    t.without_an_answer();
    write_json(&out.join("selftest.json"), &t.checks)?;
    let failed: Vec<String> = t
        .checks
        .iter()
        .filter(|c| !c.ok)
        .map(|c| format!("{}: {}", c.page, c.what))
        .collect();
    println!("{} checks, {} failed", t.checks.len(), failed.len());
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join("; "))
    }
}
