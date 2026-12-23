//! `RunWinMain`: every process of the browser starts here.

use std::ffi::{CStr, c_void};
use std::path::Path;
use std::sync::Arc;

use cef::{CefString, MainArgs, Settings, sys};
use sp_web::protocol::PIPE_SWITCH;
use sp_web_trial::bundle::CEF_API_HASH;
use sp_web_trial::config::{CONFIG_SWITCH, TrialConfig};
use sp_web_trial::win::token;
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

use crate::state::Shared;
use crate::{app, serve, trial};

/// The host's own exit codes; CEF's are passed on as they are.
pub const FAILED: i32 = 101;
const PANICKED: i32 = 102;

/// Called by CEF's bootstrap. `sandbox_info` is null when it runs without a
/// sandbox.
///
/// # Safety
/// Only CEF's `bootstrap.exe` calls this, with its own valid arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn RunWinMain(
    instance: sys::HINSTANCE,
    _command_line: *const u16,
    _show: i32,
    sandbox_info: *mut c_void,
    _version: *mut c_void,
) -> i32 {
    // A panic must not run into the bootstrap's frames.
    std::panic::catch_unwind(|| start(instance, sandbox_info.cast())).unwrap_or_else(|_| {
        // The panic's text is already in host.log. CEF's threads still run and
        // cannot be shut down from here.
        end_now(PANICKED);
        PANICKED
    })
}

/// End this process at once, without CEF's clean-up.
pub fn end_now(code: i32) {
    // SAFETY: ends this process only.
    if let Err(e) = unsafe { TerminateProcess(GetCurrentProcess(), code as u32) } {
        eprintln!("ending the host: {e}");
    }
}

/// CEF's hash over the interface our bindings use. The first call also fixes
/// the interface version for this process, so it comes before any other call.
fn api_hash() -> String {
    // SAFETY: CEF returns a static string that ends with a zero, or null.
    unsafe {
        let hash = sys::cef_api_hash(sys::CEF_API_VERSION, 0);
        if hash.is_null() {
            return String::new();
        }
        CStr::from_ptr(hash).to_string_lossy().into_owned()
    }
}

fn start(instance: sys::HINSTANCE, sandbox_info: *mut u8) -> i32 {
    let hash = api_hash();
    if hash != CEF_API_HASH {
        eprintln!("libcef.dll has the interface {hash}, the host was built for {CEF_API_HASH}");
        return FAILED;
    }
    let args = MainArgs { instance };
    // The children need no config: their switches come from the browser.
    let mut child_app = app::app(None);
    let code = cef::execute_process(Some(&args), Some(&mut child_app), sandbox_info);
    if code >= 0 {
        return code;
    }
    match browser(&args, sandbox_info, hash) {
        Ok(code) => code,
        Err(e) => {
            // The starter gives the host a file for this (`run::HOST_LOG`).
            eprintln!("error: {e}");
            FAILED
        }
    }
}

fn argument(switch: &str) -> Option<String> {
    let prefix = format!("--{switch}=");
    std::env::args().find_map(|a| a.strip_prefix(&prefix).map(str::to_string))
}

fn config() -> Result<TrialConfig, String> {
    let arg = argument(CONFIG_SWITCH)
        .ok_or_else(|| format!("the host needs --{PIPE_SWITCH}= or --{CONFIG_SWITCH}="))?;
    TrialConfig::load(Path::new(&arg))
}

/// The browser's settings. `profile`: its logins and its cache.
pub fn settings(profile: &Path, log: &Path, level: cef::LogSeverity, sandbox: bool) -> Settings {
    let path = |p: &Path| CefString::from(p.to_string_lossy().as_ref());
    Settings {
        no_sandbox: i32::from(!sandbox),
        // CEF runs its own threads; the main one waits for its orders.
        multi_threaded_message_loop: 1,
        windowless_rendering_enabled: 1,
        // Nobody configures the browser through the command line.
        command_line_args_disabled: 1,
        root_cache_path: path(profile),
        cache_path: path(profile),
        log_file: path(log),
        log_severity: level,
        accept_language_list: CefString::from("sk-SK,sk,en-US,en"),
        ..Settings::default()
    }
}

fn browser(args: &MainArgs, sandbox_info: *mut u8, api_hash: String) -> Result<i32, String> {
    token::refuse_admin()?;
    if let Some(pipe) = argument(PIPE_SWITCH) {
        return serve::run(args, sandbox_info, &pipe);
    }
    let cfg = config()?;
    std::fs::create_dir_all(&cfg.profile_dir)
        .map_err(|e| format!("making the profile {}: {e}", cfg.profile_dir.display()))?;
    let log = cfg.out_dir.join("cef.log");
    let sandbox = !sandbox_info.is_null();
    let settings = settings(&cfg.profile_dir, &log, cef::LogSeverity::INFO, sandbox);
    let shared = Arc::new(Shared::new(cfg, sandbox, api_hash)?);
    let mut app = app::app(Some(shared.clone()));
    if cef::initialize(Some(args), Some(&settings), Some(&mut app), sandbox_info) == 0 {
        let code = cef::get_exit_code();
        let why = format!("CEF did not start: cef_resultcode_t {code} (cef_types.h)");
        shared.problem(why.clone());
        trial::write_report(&shared)?;
        return Err(why);
    }
    let result = trial::run(&shared);
    if let Err(e) = &result {
        shared.problem(e.clone());
    }
    drop(app);
    cef::shutdown();
    trial::write_report(&shared)?;
    result.map(|()| 0)
}
