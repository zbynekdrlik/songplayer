//! #429 / #364: the Miracast receiver. A Windows notebook (Win+K) or an
//! Android phone picks the hall in its own "cast" list; Windows' receiver
//! (`Windows.Media.Miracast`) takes the connection, and this program hands
//! the compressed picture and the sound to SongPlayer over the notebook
//! share's WebSocket (`/api/v1/share/ws`), as one more sharer of `-3`.
//!
//! - [`args`]: the command line (the name shown, the server);
//! - [`wire`]: the received samples as the share's messages;
//! - [`link`]: the WebSocket;
//! - `receiver`, `reader`: Windows' receiver and its media source.
//!
//! It is a process of its own, so a fault of Windows' receiver or of a radio
//! driver cannot touch the program, and it can run on another PC of the LAN
//! when the wall PC has no usable radio.

pub mod args;
pub mod link;
pub mod wire;

#[cfg(windows)]
mod reader;
#[cfg(windows)]
mod receiver;

/// The program: its exit code (2: a wrong command line, 1: it could not
/// receive; SongPlayer ends it by a kill).
#[cfg_attr(test, mutants::skip)]
pub fn run_main() -> i32 {
    let args = match args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(why) => {
            eprintln!("sp-cast: {why}");
            return 2;
        }
    };
    run(args)
}

#[cfg(windows)]
#[cfg_attr(test, mutants::skip)]
fn run(args: args::Args) -> i32 {
    match receiver::run(&args) {
        Ok(()) => 0,
        Err(why) => {
            // SongPlayer shows this line as the reason (`share.cast`).
            println!("state ended: {why}");
            1
        }
    }
}

#[cfg(not(windows))]
#[cfg_attr(test, mutants::skip)]
fn run(_args: args::Args) -> i32 {
    eprintln!("sp-cast: the receiver runs on Windows only");
    1
}
