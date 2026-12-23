//! The browser's command line and the moment CEF is ready.

use std::sync::Arc;

use cef::*;
use sp_web_trial::switches::{DISABLE_FEATURES, features, switches};

use crate::state::Shared;

/// `shared` is there only in the browser process.
pub fn app(shared: Option<Arc<Shared>>) -> App {
    HostApp::new(shared)
}

wrap_app! {
    struct HostApp {
        shared: Option<Arc<Shared>>,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let child = process_type.is_some_and(|t| !t.to_string().is_empty());
            let (Some(shared), Some(line), false) = (&self.shared, command_line, child) else {
                return;
            };
            for (name, value) in switches(&shared.cfg.browser()) {
                match value {
                    Some(v) => line.append_switch_with_value(Some(&name.into()), Some(&v.as_str().into())),
                    None => line.append_switch(Some(&name.into())),
                }
            }
            let name = CefString::from(DISABLE_FEATURES);
            let ours = features(&CefString::from(&line.switch_value(Some(&name))).to_string());
            line.remove_switch(Some(&name));
            line.append_switch_with_value(Some(&name), Some(&ours.as_str().into()));
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            self.shared.clone().map(HostProcess::new)
        }
    }
}

wrap_browser_process_handler! {
    struct HostProcess {
        shared: Arc<Shared>,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            self.shared.change(|s| s.ready = true);
        }

        /// A second host on the same profile: CEF would open a window here.
        fn on_already_running_app_relaunch(
            &self,
            _command_line: Option<&mut CommandLine>,
            _current_directory: Option<&CefString>,
        ) -> ::std::os::raw::c_int {
            self.shared.refuse("second start on this profile");
            1
        }
    }
}
