//! What CEF tells about one page, and what the page asks for.

use std::collections::{BTreeMap, HashSet};
use std::os::raw::c_int;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cef::*;
use sp_web::ask::{Answer, Question};
use sp_web::css;
use sp_web::load_watch::{Load, LoadWatch};
use sp_web::protocol::{Event, MAX_SOUND_FRAMES, Page, Sound, View};
use sp_web::reach;
use sp_web::win::clock::now_100ns;

use super::host::{Host, lock};
use super::ring::{self, Source};
use crate::client::{SOUND_BLOCK, SOUND_RATE};
use crate::refusals::{
    Downloads, FileDialogs, Menus, MessageBoxes, Pending, Permissions, Refusals,
};

/// The page's questions; on CEF's UI thread only.
#[derive(Default)]
struct Asks {
    /// Somebody looks at the page.
    watched: bool,
    count: u64,
    /// Those that wait for an answer.
    open: BTreeMap<u64, Pending>,
}

/// One open page.
pub struct Tab {
    host: Arc<Host>,
    page: Page,
    view: Mutex<View>,
    css: Mutex<String>,
    load: Mutex<LoadWatch>,
    /// Until CEF has closed it.
    browser: Mutex<Option<Browser>>,
    /// Which click of a row holds the mouse button down, 0 = none does.
    pub held: AtomicU8,
    /// A text is marked in it.
    marked: AtomicBool,
    /// The channels of its running sound.
    channels: AtomicUsize,
    /// What it was refused, each told once.
    refused: Mutex<HashSet<&'static str>>,
    asks: Mutex<Asks>,
}

impl Tab {
    pub fn new(host: Arc<Host>, page: Page, view: View, css: String) -> Self {
        Self {
            host,
            page,
            view: Mutex::new(view),
            css: Mutex::new(css),
            load: Mutex::default(),
            browser: Mutex::default(),
            held: AtomicU8::new(0),
            marked: AtomicBool::new(false),
            channels: AtomicUsize::new(0),
            refused: Mutex::default(),
            asks: Mutex::default(),
        }
    }

    pub fn browser(&self) -> Option<Browser> {
        lock(&self.browser).clone()
    }

    pub fn view(&self) -> View {
        *lock(&self.view)
    }

    pub fn set_view(&self, view: View) {
        *lock(&self.view) = view;
    }

    /// Whether somebody looks at the page; nobody's questions are cancelled.
    pub fn watch(&self, on: bool) {
        lock(&self.asks).watched = on;
        if !on {
            self.cancel_all();
        }
    }

    /// CEF may ask or close at once when it is answered, so the lock is free
    /// then.
    pub fn answer(&self, ask: u64, answer: Answer) {
        let pending = lock(&self.asks).open.remove(&ask);
        if let Some(pending) = pending {
            pending.answer(answer);
        }
    }

    pub fn cancel_all(&self) {
        let open = std::mem::take(&mut lock(&self.asks).open);
        for pending in open.into_values() {
            pending.answer(Answer::Cancel);
        }
    }

    /// New CSS, also for the document that is shown.
    pub fn set_css(&self, css: String) {
        *lock(&self.css) = css;
        if let Some(main) = self.browser().and_then(|b| b.main_frame()) {
            self.dress(&main);
        }
    }

    /// Give the document its CSS, an empty one in place of an older one too.
    fn dress(&self, main: &Frame) {
        let script = css::script(&lock(&self.css));
        main.execute_java_script(Some(&script.as_str().into()), None, 0);
    }

    /// The main document came; `frame` is any frame's.
    fn dress_main(&self, frame: Option<&mut Frame>) {
        if let Some(main) = frame.filter(|f| f.is_main() == 1)
            && !lock(&self.css).is_empty()
        {
            self.dress(main);
        }
    }

    /// `address`: what was loaded, for a failure.
    fn tell(&self, load: Option<Load>, address: &str) {
        let page = self.page;
        self.host.out.event(&match load {
            None => return,
            Some(Load::Loading) => Event::Loading { page },
            Some(Load::Committed) => Event::Committed { page },
            Some(Load::GivenUp) => Event::GivenUp { page },
            Some(Load::Loaded { status }) => Event::Loaded { page, status },
            Some(Load::Failed { code }) => Event::LoadFailed {
                page,
                code,
                server: reach::server(address),
            },
        });
    }

    fn picture(&self, type_: PaintElementType, source: &Source) {
        let at = now_100ns();
        if type_ == PaintElementType::POPUP {
            // An open drop-down list: the page is drawn again with it.
            if ring::list(self.page, source, &self.host.out) {
                self.draw_again();
            }
        } else if !ring::picture(self.page, source, at, &self.host.out) {
            // A page that stands still paints no other one by itself.
            self.draw_again();
        }
    }

    fn draw_again(&self) {
        if let Some(host) = self.browser().and_then(|b| b.host()) {
            host.invalidate(PaintElementType::VIEW);
        }
    }
}

impl Refusals for Tab {
    fn refused(&self, what: &'static str) {
        if lock(&self.refused).insert(what) {
            self.host.out.event(&Event::Refused {
                page: self.page,
                what: what.to_string(),
            });
        }
    }

    fn ask(&self, server: String, question: Question, how: Pending) -> bool {
        let ask = {
            let mut asks = lock(&self.asks);
            if !asks.watched {
                return false;
            }
            asks.count += 1;
            let ask = asks.count;
            asks.open.insert(ask, how);
            ask
        };
        self.host.out.event(&Event::Asked {
            page: self.page,
            ask,
            server,
            question,
        });
        true
    }

    fn messages_over(&self) {
        let message =
            |(ask, how): (&u64, &Pending)| matches!(how, Pending::Message(_)).then_some(*ask);
        let over: Vec<u64> = lock(&self.asks).open.iter().filter_map(message).collect();
        for ask in over {
            let page = self.page;
            self.host.out.event(&Event::AskOver { page, ask });
            self.answer(ask, Answer::Cancel);
        }
    }
}

pub fn client(tab: &Arc<Tab>) -> Client {
    PageClient::new(tab.clone())
}

wrap_client! {
    struct PageClient {
        tab: Arc<Tab>,
    }

    impl Client {
        fn audio_handler(&self) -> Option<AudioHandler> {
            Some(PageSound::new(self.tab.clone()))
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(Menus::new(self.tab.clone()))
        }

        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(FileDialogs::new(self.tab.clone()))
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(Quiet::new(self.tab.clone()))
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(Downloads::new(self.tab.clone()))
        }

        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            Some(MessageBoxes::new(self.tab.clone()))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(Life::new(self.tab.clone()))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(PageLoads::new(self.tab.clone()))
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(Permissions::new(self.tab.clone()))
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            Some(PagePictures::new(self.tab.clone()))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(PageRequests::new(self.tab.clone()))
        }
    }
}

wrap_display_handler! {
    struct Quiet {
        tab: Arc<Tab>,
    }

    impl DisplayHandler {
        /// A page's console stays out of our logs: it can hold anything.
        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            _level: LogSeverity,
            _message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: c_int,
        ) -> c_int {
            1
        }
    }
}

wrap_life_span_handler! {
    struct Life {
        tab: Arc<Tab>,
    }

    impl LifeSpanHandler {
        /// A link to a new window opens in the same page.
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            user_gesture: c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut c_int>,
        ) -> c_int {
            // Only a person's click: a script's window is an advertisement.
            if user_gesture == 0 {
                self.tab.refused("new window");
            } else if let Some(main) = browser.and_then(|b| b.main_frame()) {
                main.load_url(target_url);
            }
            1
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            *lock(&self.tab.browser) = browser.cloned();
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            self.tab.cancel_all();
            let gone = lock(&self.tab.browser).take();
            drop(gone);
            self.tab.host.closed(self.tab.page);
        }
    }
}

wrap_load_handler! {
    struct PageLoads {
        tab: Arc<Tab>,
    }

    impl LoadHandler {
        fn on_load_start(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition_type: TransitionType,
        ) {
            if frame.as_ref().is_some_and(|f| f.is_main() == 1) {
                let load = lock(&self.tab.load).committed();
                self.tab.tell(load, "");
            }
            self.tab.dress_main(frame);
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            http_status_code: c_int,
        ) {
            if frame.as_ref().is_some_and(|f| f.is_main() == 1) {
                let load = lock(&self.tab.load).end(http_status_code);
                self.tab.tell(load, "");
            }
            // Again: the page's own script may have set the list anew.
            self.tab.dress_main(frame);
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            _error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            if frame.is_some_and(|f| f.is_main() == 1) {
                let load = lock(&self.tab.load).error(error_code.get_raw());
                let address = failed_url.map(CefString::to_string).unwrap_or_default();
                self.tab.tell(load, &address);
            }
        }
    }
}

wrap_request_handler! {
    struct PageRequests {
        tab: Arc<Tab>,
    }

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: c_int,
            _is_redirect: c_int,
        ) -> c_int {
            let address = request.map(|r| CefString::from(&r.url()).to_string());
            if !address.is_some_and(|a| reach::is_page(&a)) {
                self.tab.refused("an address that is not of the web");
                return 1;
            }
            if frame.is_some_and(|f| f.is_main() == 1) {
                let load = lock(&self.tab.load).begin();
                self.tab.tell(Some(load), "");
            }
            0
        }

        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: c_int,
            _is_download: c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut c_int>,
        ) -> Option<ResourceRequestHandler> {
            Some(NoPrograms::new())
        }

        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            _status: TerminationStatus,
            error_code: c_int,
            _error_string: Option<&CefString>,
        ) {
            lock(&self.tab.load).crashed();
            self.tab.cancel_all();
            self.tab.host.out.event(&Event::Crashed {
                page: self.tab.page,
                code: error_code,
            });
        }
    }
}

wrap_resource_request_handler! {
    struct NoPrograms;

    impl ResourceRequestHandler {
        /// Judged by SongPlayer's proxy. The `cef` crate's own answer here
        /// would cancel every request.
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            ReturnValue::CONTINUE
        }

        /// No program of the PC is started for an address (`mailto:`).
        fn on_protocol_execution(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            allow_os_execution: Option<&mut c_int>,
        ) {
            if let Some(allow) = allow_os_execution {
                *allow = 0;
            }
        }
    }
}

wrap_render_handler! {
    struct PagePictures {
        tab: Arc<Tab>,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                *rect = whole(self.tab.view());
            }
        }

        fn screen_info(
            &self,
            _browser: Option<&mut Browser>,
            screen_info: Option<&mut ScreenInfo>,
        ) -> c_int {
            let Some(screen) = screen_info else { return 0 };
            let view = self.tab.view();
            screen.device_scale_factor = view.scale();
            screen.depth = 24;
            screen.depth_per_component = 8;
            screen.rect = whole(view);
            screen.available_rect = whole(view);
            1
        }

        fn on_popup_show(&self, _browser: Option<&mut Browser>, show: c_int) {
            if show == 0 {
                ring::list_at(self.tab.page, None);
                // The page under the list is not drawn again by itself.
                self.tab.draw_again();
            }
        }

        fn on_popup_size(&self, _browser: Option<&mut Browser>, rect: Option<&Rect>) {
            if let Some(rect) = rect {
                let view = self.tab.view();
                let at = (view.to_pixels(rect.x), view.to_pixels(rect.y));
                ring::list_at(self.tab.page, Some(at));
                // Its picture may have come before its place.
                self.tab.draw_again();
            }
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: c_int,
            height: c_int,
        ) {
            let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
                return;
            };
            if buffer.is_null() || width == 0 || height == 0 {
                return;
            }
            let length = width as usize * height as usize * 4;
            // SAFETY: CEF's buffer is `width * height * 4` bytes and valid
            // until this returns.
            let bytes = unsafe { std::slice::from_raw_parts(buffer, length) };
            self.tab.picture(type_, &Source::Memory { bytes, width, height });
        }

        fn on_accelerated_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            info: Option<&AcceleratedPaintInfo>,
        ) {
            if let Some(info) = info {
                self.tab.picture(type_, &Source::Texture(info.shared_texture_handle));
            }
        }

        /// Also with every move of the cursor, then with no text: that is told
        /// once.
        fn on_text_selection_changed(
            &self,
            _browser: Option<&mut Browser>,
            selected_text: Option<&CefString>,
            _selected_range: Option<&Range>,
        ) {
            let text = selected_text.map(CefString::to_string).unwrap_or_default();
            let was = self.tab.marked.swap(!text.is_empty(), Ordering::Relaxed);
            if was || !text.is_empty() {
                self.tab.host.out.event(&Event::marked(self.tab.page, &text));
            }
        }
    }
}

fn whole(view: View) -> Rect {
    let (width, height) = view.units();
    Rect {
        x: 0,
        y: 0,
        width,
        height,
    }
}

wrap_audio_handler! {
    struct PageSound {
        tab: Arc<Tab>,
    }

    impl AudioHandler {
        /// Taking the sound here also mutes the page on the PC.
        fn audio_parameters(
            &self,
            _browser: Option<&mut Browser>,
            params: Option<&mut AudioParameters>,
        ) -> c_int {
            if let Some(p) = params {
                p.channel_layout = ChannelLayout::LAYOUT_STEREO;
                p.sample_rate = SOUND_RATE;
                p.frames_per_buffer = SOUND_BLOCK;
            }
            1
        }

        fn on_audio_stream_started(
            &self,
            _browser: Option<&mut Browser>,
            params: Option<&AudioParameters>,
            channels: c_int,
        ) {
            // Another rate would play at the wrong pitch: rather no sound.
            let right = params.is_some_and(|p| p.sample_rate == SOUND_RATE);
            let channels = if right { channels.max(0) as usize } else { 0 };
            self.tab.channels.store(channels, Ordering::Relaxed);
            if channels == 0 {
                let text = format!("page {}: its sound is not 48 kHz", self.tab.page.id);
                self.tab.host.out.event(&Event::Problem { text });
            }
        }

        fn on_audio_stream_packet(
            &self,
            _browser: Option<&mut Browser>,
            data: *mut *const f32,
            frames: c_int,
            _pts: i64,
        ) {
            let at_100ns = now_100ns();
            let channels = self.tab.channels.load(Ordering::Relaxed);
            let frames = frames.max(0) as usize;
            if data.is_null() || channels == 0 || frames == 0 || frames > MAX_SOUND_FRAMES {
                return;
            }
            // SAFETY: `data` holds one pointer per channel, each to `frames`
            // samples, valid until this returns; one channel is both sides.
            let (left, right) = unsafe {
                let (left, right) = (*data, *data.add(channels.min(2) - 1));
                if left.is_null() || right.is_null() {
                    return;
                }
                (
                    std::slice::from_raw_parts(left, frames),
                    std::slice::from_raw_parts(right, frames),
                )
            };
            let samples = left.iter().zip(right).flat_map(|(l, r)| [*l, *r]).collect();
            self.tab.host.out.sound(&Sound {
                page: self.tab.page,
                at_100ns,
                samples,
            });
        }

        fn on_audio_stream_stopped(&self, _browser: Option<&mut Browser>) {}

        fn on_audio_stream_error(
            &self,
            _browser: Option<&mut Browser>,
            _message: Option<&CefString>,
        ) {
            // Closing a page cuts its running sound: CEF calls that an error.
            if self.tab.browser().is_some() {
                let text = format!("page {}: its sound failed", self.tab.page.id);
                self.tab.host.out.event(&Event::Problem { text });
            }
        }
    }
}
