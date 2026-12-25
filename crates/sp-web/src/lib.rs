//! #415: what SongPlayer, the web page host and the host's trial share. No
//! CEF, nothing that opens a port.
//!
//! - `bundle`: OBS's pinned CEF build, downloaded and checked;
//! - `switches`: the browser's command line (network, sound, GPU);
//! - `reach`: which addresses of this PC no page may open;
//! - `roles`: what a process of the browser is;
//! - `protocol`: what SongPlayer and the host say to each other over the pipe;
//! - `ask`: what a page asks a person, and the answer;
//! - `short`: a page's text made to fit one message;
//! - `css`: the operator's CSS over a page's own;
//! - `load_watch`, `slots`: the host's decisions that need no CEF;
//! - `zoom`: a page's size and points under its own zoom;
//! - `win`: the contained start (Job object, a token without admin rights).

pub mod ask;
pub mod bundle;
pub mod css;
pub mod load_watch;
pub mod protocol;
pub mod reach;
pub mod roles;
pub mod short;
pub mod slots;
pub mod switches;
pub mod zoom;

#[cfg(windows)]
pub mod win;
