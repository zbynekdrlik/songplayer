//! `RunWinMain`: every process of the browser starts here.

use std::ffi::{CStr, c_void};
use std::path::Path;
use std::sync::Arc;

use cef::{CefString, MainArgs, Settings, sys};
use sp_web_trial::bundle::CEF_API_HASH;
use sp_web_trial::config::{CONFIG_SWITCH, TrialConfig};
use sp_web_trial::win::token;
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

use crate::state::Shared;
use crate::{app, trial};

/// The host's own exit codes; CEF's are passed on as they are.
const FAILED: i32 = 101;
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
        // cannot be shut down from here: end at once, without their clean-up.
        // SAFETY: ends this process only.
        if let Err(e) = unsafe { TerminateProcess(GetCurrentProcess(), PANICKED as u32) } {
            eprintln!("ending the host: {e}");
        }
        PANICKED
    })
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

fn config() -> Result<TrialConfig, String> {
    let prefix = format!("--{CONFIG_SWITCH}=");
    let arg = std::env::args()
        .find_map(|a| a.strip_prefix(&prefix).map(str::to_string))
        .ok_or_else(|| format!("the host needs {prefix}<file>"))?;
    TrialConfig::load(Path::new(&arg))
}

fn browser(args: &MainArgs, sandbox_info: *mut u8, api_hash: String) -> Result<i32, String> {
    token::refuse_admin()?;
    let cfg = config()?;
    std::fs::create_dir_all(&cfg.profile_dir)
        .map_err(|e| format!("making the profile {}: {e}", cfg.profile_dir.display()))?;
    let path = |p: &Path| CefString::from(p.to_string_lossy().as_ref());
    let settings = Settings {
        no_sandbox: i32::from(sandbox_info.is_null()),
        // CEF runs its own threads; this one runs the trial.
        multi_threaded_message_loop: 1,
        windowless_rendering_enabled: 1,
        // Nobody configures the browser through the command line.
        command_line_args_disabled: 1,
        root_cache_path: path(&cfg.profile_dir),
        cache_path: path(&cfg.profile_dir),
        log_file: path(&cfg.out_dir.join("cef.log")),
        log_severity: cef::LogSeverity::INFO,
        accept_language_list: CefString::from("sk-SK,sk,en-US,en"),
        ..Settings::default()
    };
    let shared = Arc::new(Shared::new(cfg, !sandbox_info.is_null(), api_hash)?);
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
