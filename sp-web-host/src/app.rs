//! The browser's command line and the moment CEF is ready.

use std::sync::Arc;

use cef::*;
use sp_web::switches::{self, DISABLE_FEATURES, features, switches};

use crate::state::Shared;

/// The browser process behind the command line: the trial, or SongPlayer's
/// host.
pub trait Side: Send + Sync {
    fn browser(&self) -> switches::Browser;
    /// CEF is ready, on its UI thread.
    fn ready(self: Arc<Self>);
    /// Somebody started a second host on the same profile.
    fn second_start(&self);
}

impl Side for Shared {
    fn browser(&self) -> switches::Browser {
        self.cfg.browser()
    }

    fn ready(self: Arc<Self>) {
        self.change(|s| s.ready = true);
    }

    fn second_start(&self) {
        self.refuse("second start on this profile");
    }
}

/// `side` is there only in the browser process.
pub fn app(side: Option<Arc<dyn Side>>) -> App {
    HostApp::new(side)
}

wrap_app! {
    struct HostApp {
        side: Option<Arc<dyn Side>>,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let child = process_type.is_some_and(|t| !t.to_string().is_empty());
            let (Some(side), Some(line), false) = (&self.side, command_line, child) else {
                return;
            };
            for (name, value) in switches(&side.browser()) {
                match value {
                    Some(v) => line.append_switch_with_value(Some(&name.into()), Some(&v.as_str().into())),
                    None => line.append_switch(Some(&name.into())),
                }
            }
            // Temporary: which part of the browser asks www.google.com.
            for folder in [r"D:\a\_temp\songplayer\web-host", r"C:\a\_temp\songplayer\web-host"] {
                if std::path::Path::new(folder).is_dir() {
                    let to = format!(r"{folder}\net.json");
                    line.append_switch_with_value(Some(&"log-net-log".into()), Some(&to.as_str().into()));
                }
            }
            let name = CefString::from(DISABLE_FEATURES);
            let ours = features(&CefString::from(&line.switch_value(Some(&name))).to_string());
            line.remove_switch(Some(&name));
            line.append_switch_with_value(Some(&name), Some(&ours.as_str().into()));
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            self.side.clone().map(HostProcess::new)
        }
    }
}

wrap_browser_process_handler! {
    struct HostProcess {
        side: Arc<dyn Side>,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            self.side.clone().ready();
        }

        /// A second host on the same profile: CEF would open a window here.
        fn on_already_running_app_relaunch(
            &self,
            _command_line: Option<&mut CommandLine>,
            _current_directory: Option<&CefString>,
        ) -> ::std::os::raw::c_int {
            self.side.second_start();
            1
        }
    }
}
