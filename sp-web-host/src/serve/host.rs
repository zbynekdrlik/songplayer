//! The open pages and SongPlayer's commands on them.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cef::*;
use sp_web::protocol::{ALIVE_EVERY_MS, Command, Event, Input, PROTOCOL, Page, View, stroke};
use sp_web::reach::Reach;
use sp_web::switches::{self, Gpu};

use super::link::Sender;
use super::page::{self, Tab};
use super::ring;
use crate::app::Side;
use crate::trial::{TextVia, cef_version, mouse, press, type_text};

/// `EVENTFLAG_LEFT_MOUSE_BUTTON`: the button is held.
const LEFT_DOWN: u32 = 1 << 4;
/// Pictures a second, the most CEF gives.
const FPS: i32 = 60;

#[derive(Default)]
struct Pages {
    open: HashMap<Page, Arc<Tab>>,
    quitting: bool,
}

pub struct Host {
    pub out: Sender,
    sandbox: bool,
    reach: Reach,
    proxy: u16,
    gpu: Gpu,
    pages: Mutex<Pages>,
    changed: Condvar,
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

wrap_task! {
    struct Work {
        host: Arc<Host>,
        command: Command,
    }

    impl Task {
        fn execute(&self) {
            self.host.run(self.command.clone());
        }
    }
}

// `Beat` proves that the thread of the browser still works.
wrap_task! {
    struct Beat {
        host: Arc<Host>,
    }

    impl Task {
        fn execute(&self) {
            if lock(&self.host.pages).quitting {
                return;
            }
            self.host.out.event(&Event::Alive);
            let mut next = Beat::new(self.host.clone());
            post_delayed_task(ThreadId::UI, Some(&mut next), ALIVE_EVERY_MS as i64);
        }
    }
}

impl Host {
    pub fn new(out: Sender, sandbox: bool, reach: Reach, proxy: u16, gpu: Gpu) -> Self {
        Self {
            out,
            sandbox,
            reach,
            proxy,
            gpu,
            pages: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    /// Run a command on CEF's UI thread, after those before it.
    pub fn post(self: &Arc<Self>, command: Command) {
        post_task(ThreadId::UI, Some(&mut Work::new(self.clone(), command)));
    }

    /// Wait until the last page is closed after `Quit`.
    pub fn wait_closed(&self, time: Duration) -> bool {
        let open = |p: &mut Pages| !p.quitting || !p.open.is_empty();
        let (pages, waited) = self
            .changed
            .wait_timeout_while(lock(&self.pages), time, open)
            .unwrap_or_else(PoisonError::into_inner);
        drop(pages);
        !waited.timed_out()
    }

    fn tab(&self, page: Page) -> Option<Arc<Tab>> {
        lock(&self.pages).open.get(&page).cloned()
    }

    fn browser(&self, page: Page) -> Option<Browser> {
        self.tab(page)?.browser()
    }

    fn run(self: &Arc<Self>, command: Command) {
        match command {
            Command::Start { .. } => eprintln!("a second start is ignored"),
            Command::Open {
                page,
                url,
                view,
                css,
            } => self.open(page, &url, view, css),
            Command::Close { page } => {
                if let Some(tab) = self.tab(page) {
                    close(&tab);
                }
            }
            Command::Navigate { page, url } => {
                if let Some(main) = self.browser(page).and_then(|b| b.main_frame()) {
                    main.load_url(Some(&url.as_str().into()));
                }
            }
            Command::SetView { page, view } => {
                let Some(tab) = self.tab(page) else { return };
                tab.set_view(view);
                if let Some(host) = tab.browser().and_then(|b| b.host()) {
                    host.notify_screen_info_changed();
                    host.was_resized();
                }
            }
            Command::SetCss { page, css } => {
                if let Some(tab) = self.tab(page) {
                    tab.set_css(css);
                }
            }
            Command::Input { page, input } => {
                if let Some(tab) = self.tab(page) {
                    do_input(&tab, &input);
                }
            }
            Command::Watch { page, on } => {
                if let Some(tab) = self.tab(page) {
                    tab.watch(on);
                }
            }
            Command::Answer { page, ask, answer } => {
                if let Some(tab) = self.tab(page) {
                    tab.answer(ask, answer);
                }
            }
            Command::Quit => self.quit(),
        }
    }

    fn open(self: &Arc<Self>, page: Page, url: &str, view: View, css: String) {
        let tab = Arc::new(Tab::new(self.clone(), page, view, css));
        {
            let mut pages = lock(&self.pages);
            if pages.quitting {
                return;
            }
            pages.open.insert(page, tab.clone());
        }
        let window = WindowInfo {
            // With Chromium's software compositor pictures come in memory.
            shared_texture_enabled: i32::from(self.gpu != Gpu::Off),
            ..WindowInfo::default().set_as_windowless(sys::HWND::default())
        };
        let settings = BrowserSettings {
            windowless_frame_rate: FPS,
            background_color: 0xffff_ffff,
            ..BrowserSettings::default()
        };
        // On this thread CEF opens it before the call returns.
        let browser = browser_host_create_browser_sync(
            Some(&window),
            Some(&mut page::client(&tab)),
            Some(&url.into()),
            Some(&settings),
            None,
            None,
        );
        if browser.is_none() {
            self.out.event(&Event::OpenFailed { page });
            self.gone(page);
        }
    }

    /// The page is closed, whoever closed it. On CEF's UI thread.
    pub fn closed(&self, page: Page) {
        self.out.event(&Event::Closed { page });
        self.gone(page);
    }

    fn gone(&self, page: Page) {
        ring::close(page);
        let (tab, last) = {
            let mut pages = lock(&self.pages);
            let tab = pages.open.remove(&page);
            (tab, pages.quitting && pages.open.is_empty())
        };
        drop(tab);
        if last {
            self.end();
        }
    }

    fn quit(&self) {
        let open: Vec<_> = {
            let mut pages = lock(&self.pages);
            pages.quitting = true;
            pages.open.values().cloned().collect()
        };
        if let Some(cookies) = cookie_manager_get_global_manager(None) {
            cookies.flush_store(None);
        }
        if open.is_empty() {
            self.end();
        }
        for tab in open {
            close(&tab);
        }
    }

    /// The last page is gone, still on CEF's UI thread.
    fn end(&self) {
        ring::end();
        self.changed.notify_all();
    }
}

impl Side for Host {
    fn browser(&self) -> switches::Browser {
        switches::Browser {
            reach: self.reach.clone(),
            proxy: Some(self.proxy),
            gpu: self.gpu,
            sound_device: false,
            fake_camera: false,
        }
    }

    fn ready(self: Arc<Self>) {
        self.out.event(&Event::Hello {
            protocol: PROTOCOL,
            cef: cef_version(),
            sandbox: self.sandbox,
        });
        post_task(ThreadId::UI, Some(&mut Beat::new(self)));
    }

    fn second_start(&self) {
        self.out.event(&Event::Problem {
            text: "a second host was started on this profile".to_string(),
        });
    }
}

/// Close the page, whatever it asks.
fn close(tab: &Tab) {
    tab.watch(false);
    if let Some(host) = tab.browser().and_then(|b| b.host()) {
        host.close_browser(1);
    }
}

/// On CEF's UI thread. SongPlayer has checked the input.
fn do_input(tab: &Tab, input: &Input) {
    let Some(browser) = tab.browser() else { return };
    let Some(host) = browser.host() else { return };
    let view = tab.view();
    let at = |x: i32, y: i32| mouse(view.to_units(x), view.to_units(y));
    let held = |x: i32, y: i32| MouseEvent {
        modifiers: LEFT_DOWN,
        ..at(x, y)
    };
    match input {
        Input::Move { x, y } => {
            let down = tab.held.load(Ordering::Relaxed) > 0;
            let event = if down { held(*x, *y) } else { at(*x, *y) };
            host.send_mouse_move_event(Some(&event), 0);
        }
        Input::Press { x, y, count } => {
            tab.held.store(*count, Ordering::Relaxed);
            host.set_focus(1);
            host.send_mouse_move_event(Some(&at(*x, *y)), 0);
            let (event, count) = (held(*x, *y), i32::from(*count));
            host.send_mouse_click_event(Some(&event), MouseButtonType::LEFT, 0, count);
        }
        Input::Release { x, y } => {
            let count = i32::from(tab.held.swap(0, Ordering::Relaxed));
            if count > 0 {
                host.send_mouse_move_event(Some(&held(*x, *y)), 0);
                host.send_mouse_click_event(Some(&at(*x, *y)), MouseButtonType::LEFT, 1, count);
            }
        }
        Input::Click { x, y, count } => {
            let (event, count) = (at(*x, *y), i32::from(*count));
            host.set_focus(1);
            host.send_mouse_move_event(Some(&event), 0);
            host.send_mouse_click_event(Some(&event), MouseButtonType::LEFT, 0, count);
            host.send_mouse_click_event(Some(&event), MouseButtonType::LEFT, 1, count);
        }
        Input::Scroll { x, y, dx, dy } => {
            host.send_mouse_wheel_event(Some(&at(*x, *y)), *dx, *dy);
        }
        Input::Key { key } => {
            host.set_focus(1);
            press(&host, key.stroke());
        }
        Input::Text { text } => {
            host.set_focus(1);
            match stroke(text) {
                Some(key) => press(&host, key),
                None => type_text(&host, text, TextVia::Commit),
            }
        }
        Input::Back => browser.go_back(),
        Input::Reload => browser.reload(),
    }
}
