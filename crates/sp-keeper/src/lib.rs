//! #414: the keeper. MediaPlayer starts `sp-keeper.exe` beside it, first
//! thing; the keeper waits until MediaPlayer's process ENDS and starts it
//! again when that end was not planned.
//!
//! - It never judges a hang: only a dead process is started again.
//! - A planned end is never undone: exit code 0, tray Exit (the app sets the
//!   keeper's event first), Windows logging off. A deploy and the installer
//!   end the keeper BEFORE the app, so nothing comes back in their way.
//! - A row of crashes ends: `sp_core::crash_restarts::WAITS_S`, then no more.
//! - The app waits for the old process's helpers (`HELPERS`) to go, or two
//!   processes would hold the same ASIO driver, Dante device or browser. The
//!   ones left are ended; after 45 s it starts whatever still runs.
//! - What the app starts ends with it (`children`), the keeper excepted.
//!
//! `policy` decides, `run` is the loop over a `System`, `record` the file the
//! app reads at its next start, `win` the Windows calls.

pub mod args;
#[cfg(windows)]
pub mod children;
pub mod logfile;
pub mod policy;
pub mod record;
pub mod run;
#[cfg(windows)]
pub mod win;

/// The keeper's exe, beside the app's.
pub const KEEPER_EXE: &str = "sp-keeper.exe";
/// The app's exe.
pub const APP_EXE: &str = "MediaPlayer.exe";
/// Our helper processes that hold a device or a surface of the old process
/// for a moment after it ended.
pub const HELPERS: [&str; 3] = ["sp-audio-host.exe", "sp-web-host.exe", "uxplay.exe"];

/// Whether a keeper watches this process; `None` off Windows.
#[cfg_attr(test, mutants::skip)] // Windows glue
pub fn kept() -> Option<bool> {
    #[cfg(windows)]
    return Some(win::kept(std::process::id()));
    #[cfg(not(windows))]
    None
}

/// Tells this process's keeper that the end that comes now is planned.
#[cfg_attr(test, mutants::skip)] // Windows glue
pub fn announce_planned_end() {
    #[cfg(windows)]
    win::announce_planned_end(std::process::id());
}

/// Starts the keeper of this process, `data_dir` being where it writes and
/// `run` what every restart by it is told ([`args::run`]).
#[cfg_attr(test, mutants::skip)] // Windows glue
pub fn start(data_dir: &std::path::Path, run: i64) -> Result<(), String> {
    #[cfg(windows)]
    return win::start_keeper(data_dir, run);
    #[cfg(not(windows))]
    {
        let _ = (data_dir, run);
        Ok(())
    }
}

/// Makes everything this process starts from now on end with it (#418). After
/// [`start`]: the keeper outlives the app.
#[cfg_attr(test, mutants::skip)] // Windows glue
pub fn hold_children() -> Result<(), String> {
    #[cfg(windows)]
    return children::hold();
    #[cfg(not(windows))]
    Ok(())
}

/// The keeper process's `main`; its exit code.
#[cfg_attr(test, mutants::skip)] // the process entry
pub fn run_main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(watch) = args::watch(&args) else {
        eprintln!("usage: sp-keeper --pid <n> --created <n> --data <dir> (MediaPlayer starts it)");
        return 2;
    };
    #[cfg(windows)]
    return win::run(&watch);
    #[cfg(not(windows))]
    {
        eprintln!("sp-keeper runs on Windows only (pid {})", watch.pid);
        2
    }
}
