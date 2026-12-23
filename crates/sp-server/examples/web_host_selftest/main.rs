//! #415: the page host as SongPlayer runs it, on a real Windows: SongPlayer's
//! own client (`web_host`) starts `sp-web-host.exe`, opens pages of a server
//! of this program's and does with them what an operator does.
//!
//! `web_host_selftest --dll <sp_web_host.dll> --tools <dir> --out <new dir>`
//!
//! Started by `.github/workflows/web-host.yml`, once as the runner's admin and
//! once from the elevated half of a UAC admin. The names `page.test`,
//! `other.test`, `rebind.test` and `trap.test` must lead to 127.0.0.1 in the
//! system's own `hosts`: SongPlayer is told something else about them
//! ([`network::Net`]), and what the browser finds out by itself must not count.

#[cfg(windows)]
mod checks;
#[cfg(windows)]
mod live;
#[cfg(windows)]
mod network;
#[cfg(windows)]
mod picture;
#[cfg(windows)]
mod server;

#[cfg(windows)]
#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .init();
    match checks::run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            println!("FAILED: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("the page host runs on Windows only");
    std::process::ExitCode::FAILURE
}
