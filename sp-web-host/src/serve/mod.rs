//! The host as SongPlayer uses it: started with `--sp-pipe=<name>`, it takes
//! its commands from that pipe and tells there what the pages do. It never
//! listens on a port, shows no window and opens no sound device.
//!
//! - `link`: the pipe;
//! - `host`: the open pages and the commands on them;
//! - `page`: what CEF tells about one page and asks for it;
//! - `ring`: a page's pictures in textures SongPlayer can read.
//!
//! Every command runs on CEF's UI thread, in the order it came. This (main)
//! thread only passes them on, and ends CEF when SongPlayer says so or is gone.

mod host;
mod link;
mod page;
mod ring;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cef::MainArgs;
use sp_web::protocol::{Command, Event, PROTOCOL};

use crate::{app, entry};
use host::Host;

const START_WAIT: Duration = Duration::from_secs(20);
/// SongPlayer waits a little longer (`web_host::client::QUIT_WAIT`).
const CLOSE_WAIT: Duration = Duration::from_secs(3);

/// Serve the pipe `name` until SongPlayer has enough.
pub fn run(args: &MainArgs, sandbox_info: *mut u8, name: &str) -> Result<i32, String> {
    let link = link::open(name)?;
    let result = serve(args, sandbox_info, &link);
    if let Err(e) = &result {
        link.out.event(&Event::Problem { text: e.clone() });
    }
    link.end();
    result.map(|()| 0)
}

fn serve(args: &MainArgs, sandbox_info: *mut u8, link: &link::Link) -> Result<(), String> {
    let first = link.commands.recv_timeout(START_WAIT);
    let Ok(Command::Start {
        protocol,
        profile_dir,
        log_dir,
        reach,
        proxy,
        gpu,
    }) = first
    else {
        return Err("SongPlayer did not start the host".to_string());
    };
    let sandbox = !sandbox_info.is_null();
    if protocol != PROTOCOL {
        // SongPlayer sees the other number and says so.
        link.out.event(&Event::Hello {
            protocol: PROTOCOL,
            cef: String::new(),
            sandbox,
        });
        return Err(format!(
            "SongPlayer speaks protocol {protocol}, not {PROTOCOL}"
        ));
    }
    let log = log_dir.join("cef.log");
    keep_last_log(&log)?;
    // Chromium's own log names addresses from INFO on.
    let settings = entry::settings(&profile_dir, &log, cef::LogSeverity::ERROR, sandbox);
    let host = Arc::new(Host::new(link.out.clone(), sandbox, reach, proxy, gpu));
    let mut app = app::app(Some(host.clone()));
    if cef::initialize(Some(args), Some(&settings), Some(&mut app), sandbox_info) == 0 {
        let code = cef::get_exit_code();
        return Err(format!("CEF did not start: cef_resultcode_t {code}"));
    }
    // It ends with SongPlayer's end of the pipe, which means the same as Quit.
    while let Ok(command) = link.commands.recv() {
        if command == Command::Quit {
            break;
        }
        host.post(command);
    }
    host.post(Command::Quit);
    if !host.wait_closed(CLOSE_WAIT) {
        // CEF cannot be shut down with a page open.
        eprintln!("error: a page did not close within {CLOSE_WAIT:?}");
        entry::end_now(entry::FAILED);
    }
    drop(app);
    drop(host);
    cef::shutdown();
    Ok(())
}

/// The log of the run before stays as `cef.old.log`.
fn keep_last_log(log: &Path) -> Result<(), String> {
    match std::fs::rename(log, log.with_file_name("cef.old.log")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("moving {}: {e}", log.display()))
        }
        _ => Ok(()),
    }
}
