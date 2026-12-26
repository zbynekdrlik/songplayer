//! What a page asks for that would open a window on the PC, in the trial and
//! in SongPlayer's host alike. A question goes to the person who looks at the
//! page, when there is one; everything else is refused.

use std::os::raw::c_int;
use std::sync::Arc;

use cef::*;
use sp_web::ask::{self, Answer, Question};
use sp_web::reach;

/// Who is told.
pub trait Refusals: Send + Sync {
    fn refused(&self, what: &'static str);

    /// Ask the person who looks at the page, `server` in its name. `false`:
    /// nobody does, and `how` was not used.
    fn ask(&self, _server: String, _question: Question, _how: Pending) -> bool {
        false
    }

    /// The message boxes that are open need no answer any more.
    fn messages_over(&self) {}
}

/// How the browser is told the answer. Dropped, the question is cancelled.
pub enum Pending {
    Message(JsdialogCallback),
    File(FileDialogCallback),
}

impl Pending {
    pub fn answer(self, answer: Answer) {
        match (self, answer) {
            (Self::Message(callback), Answer::Ok { text }) => {
                let text = text.as_deref().map(CefString::from);
                callback.cont(1, text.as_ref());
            }
            (Self::Message(callback), _) => callback.cont(0, None),
            (Self::File(callback), Answer::Files { paths }) => {
                let mut list = CefStringList::new();
                for path in &paths {
                    list.append(path);
                }
                callback.cont(Some(&mut list));
            }
            (Self::File(callback), _) => callback.cancel(),
        }
    }
}

wrap_jsdialog_handler! {
    pub struct MessageBoxes {
        to: Arc<dyn Refusals>,
    }

    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            origin_url: Option<&CefString>,
            dialog_type: JsdialogType,
            message_text: Option<&CefString>,
            default_prompt_text: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            suppress_message: Option<&mut c_int>,
        ) -> c_int {
            let said = |text: Option<&CefString>| text.map(CefString::to_string).unwrap_or_default();
            let text = said(message_text);
            let question = if dialog_type == JsdialogType::ALERT {
                Question::alert(&text)
            } else if dialog_type == JsdialogType::CONFIRM {
                Question::confirm(&text)
            } else {
                Question::prompt(&text, &said(default_prompt_text))
            };
            let server = ask::name(&reach::server_name(&said(origin_url)));
            if let Some(callback) = callback.cloned()
                && self.to.ask(server, question, Pending::Message(callback))
            {
                return 1;
            }
            self.to.refused("message box");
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

        /// The page goes on without an answer: another one takes its place.
        /// CEF calls it after each answered box too; a second one that is open
        /// then (of another frame) is cancelled with it.
        fn on_reset_dialog_state(&self, _browser: Option<&mut Browser>) {
            self.to.messages_over();
        }
    }
}

wrap_dialog_handler! {
    pub struct FileDialogs {
        to: Arc<dyn Refusals>,
    }

    impl DialogHandler {
        fn on_file_dialog(
            &self,
            browser: Option<&mut Browser>,
            mode: FileDialogMode,
            _title: Option<&CefString>,
            _default_file_path: Option<&CefString>,
            accept_filters: Option<&mut CefStringList>,
            _accept_extensions: Option<&mut CefStringList>,
            _accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> c_int {
            let many = mode == FileDialogMode::OPEN_MULTIPLE;
            // A folder and a place to save are for this PC only.
            if (many || mode == FileDialogMode::OPEN)
                && let Some(callback) = callback.as_deref().cloned()
            {
                let kinds = accept_filters.map(std::mem::take).unwrap_or_default();
                let main = browser.and_then(|b| b.main_frame());
                let address = main.map(|f| CefString::from(&f.url()).to_string());
                let server = reach::server_name(&address.unwrap_or_default());
                let question = Question::file(many, kinds);
                if self.to.ask(ask::name(&server), question, Pending::File(callback)) {
                    return 1;
                }
            }
            self.to.refused("file dialog");
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
    }
}

wrap_permission_handler! {
    pub struct Permissions {
        to: Arc<dyn Refusals>,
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
            self.to.refused("camera or microphone");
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
            self.to.refused("permission");
            if let Some(callback) = callback {
                callback.cont(PermissionRequestResult::DENY);
            }
            1
        }
    }
}

wrap_download_handler! {
    pub struct Downloads {
        to: Arc<dyn Refusals>,
    }

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> c_int {
            self.to.refused("download");
            0
        }
    }
}

wrap_context_menu_handler! {
    pub struct Menus {
        to: Arc<dyn Refusals>,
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
            self.to.refused("context menu");
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
    }
}
