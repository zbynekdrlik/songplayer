//! What CEF tells the host about the page, and what the page asks for. What
//! would open a window on the PC is answered here, so none ever opens.

use std::os::raw::c_int;
use std::sync::Arc;
use std::time::Instant;

use cef::*;
use sp_web_trial::events::{Event, page_message};
use sp_web_trial::pages::PROBE_JS;
use sp_web_trial::picture::Buffer;

use crate::paint;
use crate::state::Shared;
use crate::texture;

/// Chromium's "aborted": a load that another one replaced.
const ABORTED: i32 = -3;
/// Frames per sound block: 10 ms at 48 kHz.
const SOUND_BLOCK: c_int = 480;
const SOUND_RATE: c_int = 48_000;

fn string(text: Option<&CefString>) -> String {
    text.map(ToString::to_string).unwrap_or_default()
}

pub fn client(shared: &Arc<Shared>) -> Client {
    HostClient::new(shared.clone())
}

wrap_client! {
    struct HostClient {
        shared: Arc<Shared>,
    }

    impl Client {
        fn audio_handler(&self) -> Option<AudioHandler> {
            Some(Sound::new(self.shared.clone()))
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(Menus::new(self.shared.clone()))
        }

        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(FileDialogs::new(self.shared.clone()))
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(Display::new(self.shared.clone()))
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(Downloads::new(self.shared.clone()))
        }

        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            Some(MessageBoxes::new(self.shared.clone()))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(LifeSpan::new(self.shared.clone()))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(Loads::new(self.shared.clone()))
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(Permissions::new(self.shared.clone()))
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            Some(Pictures::new(self.shared.clone()))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(Requests::new(self.shared.clone()))
        }
    }
}

wrap_render_handler! {
    struct Pictures {
        shared: Arc<Shared>,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                *rect = Rect {
                    x: 0,
                    y: 0,
                    width: self.shared.cfg.width as c_int,
                    height: self.shared.cfg.height as c_int,
                };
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
            let at = Instant::now();
            if type_ != PaintElementType::VIEW {
                self.shared.change(|s| s.popup_pictures += 1);
                return;
            }
            self.shared.change(|s| s.memory_pictures += 1);
            let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
                return;
            };
            if buffer.is_null() {
                return;
            }
            let length = width as usize * height as usize * 4;
            // SAFETY: CEF's buffer is `width * height * 4` bytes and valid
            // until this returns.
            let bytes = unsafe { std::slice::from_raw_parts(buffer, length) };
            paint::take(&self.shared, &mut Buffer { bytes, width, height }, at);
        }

        fn on_accelerated_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            info: Option<&AcceleratedPaintInfo>,
        ) {
            let at = Instant::now();
            if type_ != PaintElementType::VIEW {
                self.shared.change(|s| s.popup_pictures += 1);
                return;
            }
            self.shared.change(|s| s.texture_pictures += 1);
            if let Some(info) = info {
                texture::take(&self.shared, info.shared_texture_handle, at);
            }
        }
    }
}

wrap_audio_handler! {
    struct Sound {
        shared: Arc<Shared>,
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
            let sample_rate = params.map_or(0, |p| p.sample_rate).max(0) as u32;
            let channels = channels.max(0) as u32;
            self.shared.sound().start(sample_rate, channels);
            self.shared.event(Event::SoundStarted {
                sample_rate,
                channels,
            });
        }

        fn on_audio_stream_packet(
            &self,
            _browser: Option<&mut Browser>,
            data: *mut *const f32,
            frames: c_int,
            pts: i64,
        ) {
            let at = self.shared.at_us(Instant::now());
            let frames = frames.max(0) as usize;
            if data.is_null() {
                return;
            }
            // SAFETY: `data` holds one pointer per channel, at least one, each
            // to `frames` samples, valid until this returns.
            let first = unsafe {
                let channel = *data;
                if channel.is_null() {
                    return;
                }
                std::slice::from_raw_parts(channel, frames)
            };
            self.shared.sound().block(at, pts, first);
        }

        fn on_audio_stream_stopped(&self, _browser: Option<&mut Browser>) {
            self.shared.event(Event::SoundStopped);
        }

        fn on_audio_stream_error(
            &self,
            _browser: Option<&mut Browser>,
            message: Option<&CefString>,
        ) {
            let text = string(message);
            // Closing the page cuts its running sound: CEF calls that an error.
            if !self.shared.change(|s| s.closing) {
                self.shared.problem(format!("the page's sound: {text}"));
            }
            self.shared.event(Event::SoundFailed { text });
        }
    }
}

wrap_life_span_handler! {
    struct LifeSpan {
        shared: Arc<Shared>,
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
            _user_gesture: c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut c_int>,
        ) -> c_int {
            self.shared.refuse("new window");
            if self.shared.cfg.reach.check(&string(target_url)).is_ok()
                && let Some(main) = browser.and_then(|b| b.main_frame())
            {
                main.load_url(target_url);
            }
            1
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let browser = browser.cloned();
            if let Some(host) = browser.as_ref().and_then(|b| b.host()) {
                self.watch_players(&host);
            }
            self.shared.change(|s| s.browser = browser);
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            texture::close();
            let gone = self.shared.change(|s| {
                s.closed = true;
                (s.players_watch.take(), s.browser.take())
            });
            drop(gone);
        }
    }
}

impl LifeSpan {
    /// Have Chromium tell which decoders its media players use. This opens no
    /// port: the messages stay in this process. On CEF's UI thread only.
    fn watch_players(&self, host: &BrowserHost) {
        let mut watch = PlayersWatch::new(self.shared.clone());
        let registration = host.add_dev_tools_message_observer(Some(&mut watch));
        let asked = host.execute_dev_tools_method(0, Some(&"Media.enable".into()), None);
        if registration.is_none() || asked == 0 {
            self.shared
                .problem("the media players cannot be watched".to_string());
        }
        self.shared.change(|s| s.players_watch = registration);
    }
}

wrap_dev_tools_message_observer! {
    struct PlayersWatch {
        shared: Arc<Shared>,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_event(
            &self,
            _browser: Option<&mut Browser>,
            method: Option<&CefString>,
            params: Option<&[u8]>,
        ) {
            let method = string(method);
            if !method.starts_with("Media.") {
                return;
            }
            match serde_json::from_slice(params.unwrap_or(b"{}")) {
                Ok(params) => self.shared.change(|s| s.players.event(&method, &params)),
                Err(e) => self.shared.problem(format!("a {method} message: {e}")),
            }
        }
    }
}

wrap_load_handler! {
    struct Loads {
        shared: Arc<Shared>,
    }

    impl LoadHandler {
        fn on_load_start(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition_type: TransitionType,
        ) {
            if let Some(frame) = frame {
                let from = CefString::from("trial://probe.js");
                frame.execute_java_script(Some(&PROBE_JS.into()), Some(&from), 1);
            }
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            http_status_code: c_int,
        ) {
            if let Some(frame) = frame.filter(|f| f.is_main() == 1) {
                self.shared.event(Event::Loaded {
                    url: CefString::from(&frame.url()).to_string(),
                    status: http_status_code,
                });
                self.shared.change(|s| s.loads += 1);
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let code = error_code.get_raw();
            if code == ABORTED || !frame.is_some_and(|f| f.is_main() == 1) {
                return;
            }
            let (url, text) = (string(failed_url), string(error_text));
            self.shared.problem(format!("the page {url} did not load: {text} ({code})"));
            self.shared.change(|s| s.load_failed = true);
            self.shared.event(Event::LoadFailed { url, code, text });
        }
    }
}

wrap_display_handler! {
    struct Display {
        shared: Arc<Shared>,
    }

    impl DisplayHandler {
        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            _level: LogSeverity,
            message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: c_int,
        ) -> c_int {
            match page_message(&string(message)) {
                None => return 0,
                Some(Err(e)) => self.shared.problem(e),
                Some(Ok(m)) if m["kind"] == "media" => {
                    let page = m["page"].as_str().unwrap_or_default().to_string();
                    self.shared.change(|s| s.add_media(page, m));
                }
                Some(Ok(message)) => self.shared.event(Event::Page { message }),
            }
            1
        }
    }
}

wrap_request_handler! {
    struct Requests {
        shared: Arc<Shared>,
    }

    impl RequestHandler {
        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            status: TerminationStatus,
            error_code: c_int,
            error_string: Option<&CefString>,
        ) {
            self.shared.event(Event::RendererGone {
                status: status.get_raw(),
                code: error_code,
                text: string(error_string),
            });
            self.shared.change(|s| {
                s.renderer_crashes += 1;
                s.needs_reload = true;
            });
        }
    }
}

wrap_jsdialog_handler! {
    struct MessageBoxes {
        shared: Arc<Shared>,
    }

    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            _origin_url: Option<&CefString>,
            _dialog_type: JsdialogType,
            _message_text: Option<&CefString>,
            _default_prompt_text: Option<&CefString>,
            _callback: Option<&mut JsdialogCallback>,
            suppress_message: Option<&mut c_int>,
        ) -> c_int {
            self.shared.refuse("message box");
            if let Some(suppress) = suppress_message {
                *suppress = 1;
            }
            0
        }

        /// "Leave this page?": yes.
        fn on_before_unload_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _message_text: Option<&CefString>,
            _is_reload: c_int,
            callback: Option<&mut JsdialogCallback>,
        ) -> c_int {
            if let Some(callback) = callback {
                callback.cont(1, None);
            }
            1
        }
    }
}

wrap_dialog_handler! {
    struct FileDialogs {
        shared: Arc<Shared>,
    }

    impl DialogHandler {
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _mode: FileDialogMode,
            _title: Option<&CefString>,
            _default_file_path: Option<&CefString>,
            _accept_filters: Option<&mut CefStringList>,
            _accept_extensions: Option<&mut CefStringList>,
            _accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> c_int {
            self.shared.refuse("file dialog");
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
    }
}

wrap_permission_handler! {
    struct Permissions {
        shared: Arc<Shared>,
    }

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> c_int {
            self.shared.refuse("camera or microphone");
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            _requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> c_int {
            self.shared.refuse("permission");
            if let Some(callback) = callback {
                callback.cont(PermissionRequestResult::DENY);
            }
            1
        }
    }
}

wrap_download_handler! {
    struct Downloads {
        shared: Arc<Shared>,
    }

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> c_int {
            self.shared.refuse("download");
            0
        }
    }
}

wrap_context_menu_handler! {
    struct Menus {
        shared: Arc<Shared>,
    }

    impl ContextMenuHandler {
        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> c_int {
            self.shared.refuse("context menu");
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
    }
}
