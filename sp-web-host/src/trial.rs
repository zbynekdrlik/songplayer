//! The trial itself, on the host's main thread: open the page, run the
//! script, close, and write the report.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cef::*;
use sp_web::protocol::Stroke;
pub use sp_web_trial::config::TextVia;
use sp_web_trial::config::{Action, Clock, Picture};
use sp_web_trial::events::Event;
use sp_web_trial::frames::{analyse, spread};
use sp_web_trial::png_out::write_bgra;
use sp_web_trial::report::{Click, HOST_REPORT, HostReport, Rgb, write_json};
use sp_web_trial::tone::SoundMeter;
use sp_web_trial::wav::write_mono;

use crate::client;
use crate::state::{Got, Script, Shared, State, Want};

const START_WAIT: Duration = Duration::from_secs(30);
const LOAD_WAIT: Duration = Duration::from_secs(60);
const CLOSE_WAIT: Duration = Duration::from_secs(15);
/// For a picture that was asked for.
const PICTURE_WAIT: Duration = Duration::from_secs(2);
/// A page that crashed is loaded again after this, at most `MAX_RELOADS`
/// times in one trial.
const RELOAD_AFTER: Duration = Duration::from_millis(500);
const MAX_RELOADS: u64 = 5;

/// Our clock: asks CEF for one picture per period.
struct Ticker {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Ticker {
    fn start(host: BrowserHost, fps: u32) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("page-clock".into())
            .spawn(move || {
                let start = Instant::now();
                let mut tick = 0u64;
                while !stopped.load(Ordering::Relaxed) {
                    host.send_external_begin_frame();
                    // The next period that is still ahead: a late tick is
                    // skipped, never made up for.
                    let now = start.elapsed().as_nanos() as u64;
                    tick = (tick + 1).max(now * u64::from(fps) / 1_000_000_000 + 1);
                    let next = Duration::from_nanos(tick * 1_000_000_000 / u64::from(fps));
                    std::thread::sleep(next.saturating_sub(start.elapsed()));
                }
            })
            .map_err(|e| format!("the page's clock: {e}"))?;
        Ok(Self { stop, thread })
    }

    fn end(self) -> Result<(), String> {
        self.stop.store(true, Ordering::Relaxed);
        let ended = self.thread.join();
        ended.map_err(|_| "the page's clock panicked".to_string())
    }
}

pub fn run(shared: &Arc<Shared>) -> Result<(), String> {
    shared
        .wait(START_WAIT, |s| s.ready.then_some(()))
        .ok_or("CEF was not ready within 30 s")?;
    shared.event(Event::Started {
        cef: cef_version(),
        sandbox: shared.sandbox,
    });
    open(shared)?;
    shared
        .wait(START_WAIT, |s| s.browser.as_ref().map(|_| ()))
        .ok_or("CEF opened no browser within 30 s")?;
    let host = page(shared)?;
    let ticker = match shared.cfg.clock {
        Clock::Timer => None,
        Clock::External => Some(Ticker::start(host.clone(), shared.cfg.fps)?),
    };
    let mut script = Script::default();
    let played = play(shared, &mut script);
    // The browser is closed in any case: CEF cannot end with one open.
    let stopped = ticker.map_or(Ok(()), Ticker::end);
    shared.change(|s| s.closing = true);
    host.close_browser(1);
    drop(host);
    let closed = shared
        .wait(CLOSE_WAIT, |s| s.closed.then_some(()))
        .ok_or("the browser did not close within 15 s".to_string());
    shared.change(|s| s.script = script);
    played.and(stopped).and(closed)?;
    shared.event(Event::Finished);
    Ok(())
}

fn open(shared: &Arc<Shared>) -> Result<(), String> {
    let cfg = &shared.cfg;
    let window = WindowInfo {
        shared_texture_enabled: i32::from(cfg.picture == Picture::Texture),
        external_begin_frame_enabled: i32::from(cfg.clock == Clock::External),
        ..WindowInfo::default().set_as_windowless(sys::HWND::default())
    };
    let settings = BrowserSettings {
        windowless_frame_rate: cfg.fps as i32,
        background_color: 0xffff_ffff,
        ..BrowserSettings::default()
    };
    let opened = browser_host_create_browser(
        Some(&window),
        Some(&mut client::client(shared)),
        Some(&cfg.url.as_str().into()),
        Some(&settings),
        None,
        None,
    );
    if opened == 1 {
        Ok(())
    } else {
        Err("CEF refused to open a browser".to_string())
    }
}

fn page(shared: &Shared) -> Result<BrowserHost, String> {
    let browser = shared.browser().ok_or("the browser is gone")?;
    browser
        .host()
        .ok_or_else(|| "the browser has no host".to_string())
}

fn play(shared: &Arc<Shared>, script: &mut Script) -> Result<(), String> {
    // Chromium's own error page ends a load too: the failure counts first.
    let ended = |s: &mut State| (s.load_failed || s.loads > 0).then_some(s.load_failed);
    match shared.wait(LOAD_WAIT, ended) {
        Some(true) => return Err("the page did not load".to_string()),
        Some(false) => {}
        None => return Err("the page did not load within 60 s".to_string()),
    }
    let start = Instant::now();
    for (index, step) in shared.cfg.ordered_steps().into_iter().enumerate() {
        wait_and_reload(shared, start + Duration::from_millis(step.at_ms))?;
        act(shared, &step.action, script).map_err(|e| format!("script step {}: {e}", index + 1))?;
        shared.event(Event::Step { index });
    }
    wait_and_reload(
        shared,
        start + Duration::from_millis(shared.cfg.duration_ms),
    )?;
    save_picture(shared, "final", script)?;
    flush_cookies(shared)
}

/// Wait for `until`; load the page again whenever its process ends.
fn wait_and_reload(shared: &Shared, until: Instant) -> Result<(), String> {
    let gone = |s: &mut State| std::mem::take(&mut s.needs_reload).then_some(s.renderer_crashes);
    while let Some(crashes) = shared.wait_until(until, gone) {
        if crashes > MAX_RELOADS {
            return Err(format!("the page's process ended {crashes} times"));
        }
        std::thread::sleep(RELOAD_AFTER);
        shared.browser().ok_or("the browser is gone")?.reload();
    }
    Ok(())
}

/// Ask for the next picture that answers `want`.
fn ask(shared: &Shared, want: Want) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    shared.change(|s| s.wants.insert(id, want));
    id
}

fn answer(shared: &Shared, id: u64) -> Option<Got> {
    let got = shared.wait(PICTURE_WAIT, |s| s.got.remove(&id));
    if got.is_none() {
        shared.change(|s| s.wants.remove(&id));
    }
    got
}

/// Have the page painted now and take what `want` says from it.
fn look(shared: &Shared, want: Want) -> Result<Got, String> {
    let id = ask(shared, want);
    page(shared)?.invalidate(PaintElementType::VIEW);
    answer(shared, id).ok_or_else(|| "no picture came within 2 s".to_string())
}

fn colour_at(shared: &Shared, x: i32, y: i32) -> Result<Rgb, String> {
    match look(shared, Want::Pixel { x, y })? {
        Got::Pixel { colour, .. } => Ok(colour),
        Got::Whole { .. } => Err("a whole picture instead of a pixel".to_string()),
    }
}

fn save_picture(shared: &Shared, name: &str, script: &mut Script) -> Result<(), String> {
    let Got::Whole {
        bgra,
        width,
        height,
    } = look(shared, Want::Whole)?
    else {
        return Err("a pixel instead of a whole picture".to_string());
    };
    let file = format!("{name}.png");
    write_bgra(&shared.cfg.out_dir.join(&file), width, height, &bgra)?;
    script.snapshots.push(file);
    Ok(())
}

fn act(shared: &Arc<Shared>, action: &Action, script: &mut Script) -> Result<(), String> {
    match action {
        Action::Click { x, y, watch } => {
            let click = click(shared, (*x, *y), watch.unwrap_or((*x, *y)))?;
            script.clicks.push(click);
        }
        Action::Text { text, via } => type_text(&page(shared)?, text, *via),
        Action::Key { code } => press(
            &page(shared)?,
            Stroke {
                code: *code,
                character: None,
                shift: false,
            },
        ),
        Action::Wheel { x, y, dy } => {
            page(shared)?.send_mouse_wheel_event(Some(&mouse(*x, *y)), 0, *dy);
        }
        Action::Probe { name, x, y } => {
            let colour = colour_at(shared, *x, *y)?;
            script.probes.insert(name.clone(), colour);
        }
        Action::Snapshot { name } => save_picture(shared, name, script)?,
        Action::Navigate { url } => shared
            .browser()
            .and_then(|b| b.main_frame())
            .ok_or("the page is gone")?
            .load_url(Some(&url.as_str().into())),
        Action::Reload => shared.browser().ok_or("the browser is gone")?.reload(),
        Action::FlushCookies => flush_cookies(shared)?,
        Action::Panic => panic!("the script asked for a panic"),
    }
    Ok(())
}

pub fn mouse(x: i32, y: i32) -> MouseEvent {
    MouseEvent { x, y, modifiers: 0 }
}

fn click(shared: &Shared, at: (i32, i32), watch: (i32, i32)) -> Result<Click, String> {
    let host = page(shared)?;
    let (x, y) = watch;
    let before = colour_at(shared, x, y)?;
    let event = mouse(at.0, at.1);
    host.set_focus(1);
    host.send_mouse_move_event(Some(&event), 0);
    let id = ask(shared, Want::Change { x, y, before });
    let clicked = Instant::now();
    host.send_mouse_click_event(Some(&event), MouseButtonType::LEFT, 0, 1);
    host.send_mouse_click_event(Some(&event), MouseButtonType::LEFT, 1, 1);
    let (changed_after_ms, after) = match answer(shared, id) {
        Some(Got::Pixel { colour, at }) => {
            let ms = at.saturating_duration_since(clicked).as_secs_f64() * 1000.0;
            (Some(ms), Some(colour))
        }
        Some(Got::Whole { .. }) | None => (None, None),
    };
    Ok(Click {
        x: at.0,
        y: at.1,
        changed_after_ms,
        before: Some(before),
        after,
    })
}

/// `EVENTFLAG_SHIFT_DOWN`.
const SHIFT_DOWN: u32 = 1 << 1;

pub fn type_text(host: &BrowserHost, text: &str, via: TextVia) {
    match via {
        TextVia::Commit => {
            // "No range": the text goes to the cursor.
            let none = Range {
                from: u32::MAX,
                to: u32::MAX,
            };
            host.ime_commit_text(Some(&text.into()), Some(&none), 0);
        }
        TextVia::Keys => {
            for unit in text.encode_utf16() {
                host.send_key_event(Some(&KeyEvent {
                    type_: KeyEventType::CHAR,
                    windows_key_code: i32::from(unit),
                    character: unit,
                    unmodified_character: unit,
                    ..KeyEvent::default()
                }));
            }
        }
    }
}

pub fn press(host: &BrowserHost, stroke: Stroke) {
    let key = |type_| KeyEvent {
        type_,
        modifiers: if stroke.shift { SHIFT_DOWN } else { 0 },
        windows_key_code: stroke.code,
        ..KeyEvent::default()
    };
    host.send_key_event(Some(&key(KeyEventType::RAWKEYDOWN)));
    if let Some(unit) = stroke.character {
        host.send_key_event(Some(&KeyEvent {
            character: unit,
            unmodified_character: unit,
            windows_key_code: i32::from(unit),
            ..key(KeyEventType::CHAR)
        }));
    }
    host.send_key_event(Some(&key(KeyEventType::KEYUP)));
}

wrap_completion_callback! {
    struct Flushed {
        shared: Arc<Shared>,
    }

    impl CompletionCallback {
        fn on_complete(&self) {
            self.shared.event(Event::CookiesFlushed);
            self.shared.change(|s| s.cookies_flushed += 1);
        }
    }
}

fn flush_cookies(shared: &Arc<Shared>) -> Result<(), String> {
    let before = shared.change(|s| s.cookies_flushed);
    let manager = cookie_manager_get_global_manager(None).ok_or("there are no cookies")?;
    let mut done = Flushed::new(shared.clone());
    if manager.flush_store(Some(&mut done)) == 0 {
        return Err("the cookies cannot be written".to_string());
    }
    shared
        .wait(START_WAIT, |s| (s.cookies_flushed > before).then_some(()))
        .ok_or_else(|| "the cookies were not written within 30 s".to_string())
}

unsafe extern "C" {
    /// `include/cef_version_info.h`; not part of the crate's bindings.
    fn cef_version_info(entry: std::os::raw::c_int) -> std::os::raw::c_int;
}

/// The version of the libcef.dll that runs, in the form of
/// `bundle::CEF_VERSION` (`sys::CEF_VERSION` is only what the bindings saw).
pub fn cef_version() -> String {
    // SAFETY: a plain lookup; 0-2 are CEF's own version, 3 its commit
    // number, 4-7 Chromium's version.
    let n = |entry| unsafe { cef_version_info(entry) };
    format!(
        "{}.{}.{}+chromium-{}.{}.{}.{}",
        n(0),
        n(1),
        n(2),
        n(4),
        n(5),
        n(6),
        n(7)
    )
}

pub fn write_report(shared: &Shared) -> Result<(), String> {
    let meter = std::mem::replace(&mut *shared.sound(), SoundMeter::new(None));
    if !meter.kept().is_empty() {
        let file = shared.cfg.out_dir.join("sound.wav");
        write_mono(&file, meter.sample_rate(), meter.kept())?;
    }
    let sound = meter.finish();
    let seconds = shared.started.elapsed().as_secs_f64();
    let report = shared.change(|s| {
        let Script {
            clicks,
            probes,
            snapshots,
        } = std::mem::take(&mut s.script);
        let copies = std::mem::take(&mut s.texture_copy_ms);
        HostReport {
            cef: cef_version(),
            cef_api_hash: shared.api_hash.clone(),
            sandbox: shared.sandbox,
            seconds,
            memory_pictures: s.memory_pictures,
            texture_pictures: s.texture_pictures,
            popup_pictures: s.popup_pictures,
            pictures: analyse(&s.paints, shared.cfg.fps),
            texture_copy_ms: (!copies.is_empty()).then(|| spread(copies)),
            texture_adapter: s.texture_adapter.take(),
            sound,
            clicks,
            probes,
            snapshots,
            renderer_crashes: s.renderer_crashes,
            media: std::mem::take(&mut s.media),
            players: s.players.list(),
            refused: std::mem::take(&mut s.refused),
            problems: std::mem::take(&mut s.problems),
        }
    });
    write_json(&shared.cfg.out_dir.join(HOST_REPORT), &report)
}
