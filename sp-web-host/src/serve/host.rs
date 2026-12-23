//! The open pages and SongPlayer's commands on them.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cef::*;
use sp_web::gate::{Gate, Step};
use sp_web::protocol::{ALIVE_EVERY_MS, Command, Event, Input, PROTOCOL, Page, View};
use sp_web::reach::Reach;
use sp_web::switches::{self, Gpu};

use super::link::Sender;
use super::page::{self, Tab};
use super::ring;
use crate::app::Side;
use crate::trial::{TextVia, cef_version, mouse, press, type_text};

/// Pictures a second, the most CEF gives.
const FPS: i32 = 60;

/// A request that waits for SongPlayer's word about its server.
struct Held {
    callback: Callback,
    /// The page whose main address this is.
    main: Option<Page>,
}

#[derive(Default)]
struct Pages {
    open: HashMap<Page, Arc<Tab>>,
    quitting: bool,
}

pub struct Host {
    pub out: Sender,
    sandbox: bool,
    reach: Reach,
    gpu: Gpu,
    gate: Mutex<Gate<Held>>,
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
    pub fn new(out: Sender, sandbox: bool, reach: Reach, gpu: Gpu) -> Self {
        Self {
            out,
            sandbox,
            reach,
            gpu,
            gate: Mutex::default(),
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
            Command::Open { page, url, view } => self.open(page, &url, view),
            Command::Close { page } => {
                if let Some(host) = self.browser(page).and_then(|b| b.host()) {
                    host.close_browser(1);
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
            Command::Input { page, input } => {
                if let Some(tab) = self.tab(page) {
                    do_input(&tab, &input);
                }
            }
            Command::Answer { ask, allowed } => self.answer(ask, allowed),
            Command::Quit => self.quit(),
        }
    }

    fn open(self: &Arc<Self>, page: Page, url: &str, view: View) {
        let tab = Arc::new(Tab::new(self.clone(), page, view));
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
        self.give_up_requests();
        if let Some(cookies) = cookie_manager_get_global_manager(None) {
            cookies.flush_store(None);
        }
        if open.is_empty() {
            self.end();
        }
        for tab in open {
            if let Some(host) = tab.browser().and_then(|b| b.host()) {
                host.close_browser(1);
            }
        }
    }

    fn give_up_requests(&self) {
        let held = lock(&self.gate).end();
        for held in held {
            held.callback.cancel();
        }
    }

    /// The last page is gone, still on CEF's UI thread.
    fn end(&self) {
        ring::end();
        // CEF must have all its objects back before it is shut down.
        self.give_up_requests();
        self.changed.notify_all();
    }

    /// A page (`main`: its main address) or a worker asks for `address`.
    pub fn request(
        &self,
        address: &str,
        main: Option<Page>,
        callback: Option<Callback>,
    ) -> ReturnValue {
        let Some(callback) = callback else {
            return ReturnValue::CANCEL;
        };
        let hold = || Held { callback, main };
        let step = lock(&self.gate).request(address, Instant::now(), hold);
        match step {
            Step::Go => ReturnValue::CONTINUE,
            Step::Refuse { origin } => {
                self.blocked(main, origin);
                ReturnValue::CANCEL
            }
            Step::Wait { ask } => {
                if let Some((ask, origin)) = ask {
                    self.out.event(&Event::Ask { ask, origin });
                }
                ReturnValue::CONTINUE_ASYNC
            }
        }
    }

    pub fn blocked(&self, main: Option<Page>, origin: String) {
        if let Some(page) = main {
            self.out.event(&Event::Blocked { page, origin });
        }
    }

    fn answer(&self, ask: u64, allowed: bool) {
        let answered = lock(&self.gate).answer(ask, allowed, Instant::now());
        let Some(answered) = answered else { return };
        for held in answered.waiting {
            if allowed {
                held.callback.cont();
            } else {
                self.blocked(held.main, answered.origin.clone());
                held.callback.cancel();
            }
        }
    }
}

impl Side for Host {
    fn browser(&self) -> switches::Browser {
        switches::Browser {
            reach: self.reach.clone(),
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

    fn requests(self: Arc<Self>) -> Option<RequestContextHandler> {
        Some(page::nobodys_requests(self))
    }
}

/// On CEF's UI thread. SongPlayer has checked the input.
fn do_input(tab: &Tab, input: &Input) {
    let Some(browser) = tab.browser() else { return };
    let Some(host) = browser.host() else { return };
    let view = tab.view();
    let at = |x: i32, y: i32| mouse(view.to_units(x), view.to_units(y));
    match input {
        Input::Click { x, y } => {
            let event = at(*x, *y);
            host.set_focus(1);
            host.send_mouse_move_event(Some(&event), 0);
            host.send_mouse_click_event(Some(&event), MouseButtonType::LEFT, 0, 1);
            host.send_mouse_click_event(Some(&event), MouseButtonType::LEFT, 1, 1);
        }
        Input::Scroll { x, y, dx, dy } => {
            host.send_mouse_wheel_event(Some(&at(*x, *y)), *dx, *dy);
        }
        Input::Key { key } => {
            host.set_focus(1);
            press(&host, key.code(), key.character());
        }
        Input::Text { text } => {
            host.set_focus(1);
            type_text(&host, text, TextVia::Commit);
        }
        Input::Back => browser.go_back(),
        Input::Reload => browser.reload(),
    }
}
