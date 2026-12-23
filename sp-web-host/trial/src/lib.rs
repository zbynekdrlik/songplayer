//! #415 phase 0: the trial of the web page host.
//!
//! The host (`sp-web-host.dll`, the crate above) shows one page off-screen
//! with CEF and measures it. This crate holds everything that needs no CEF:
//!
//! - `config`: what a trial does (page, size, rate, script), handed to the
//!   host as a JSON file;
//! - `events`: the host's event log, one JSON line each, readable even when
//!   the host was killed; `report`: the reports;
//! - `frames`, `tone`, `picture`, `png_out`, `wav`: the analysis of pictures and sound;
//! - `bundle`, `reach`, `switches` (from `sp-web`): OBS's pinned CEF build, the
//!   addresses a page may open, the browser's command line;
//! - `media`: which decoder plays;
//! - `judge`: the built-in pages and what must be true of each;
//! - `pages`: the local test pages and their server; `trap`: a port of this PC
//!   that no page may reach;
//! - `win`: a contained process (Job object), its processes, windows, sound
//!   sessions and sockets; `run` starts a host in it; `selftest` checks the
//!   host against the test pages.
//!
//! Nothing here reaches the wall, NDI or a sound device.

pub use sp_web::{bundle, reach, switches};

pub mod config;
pub mod events;
pub mod frames;
pub mod judge;
pub mod media;
pub mod pages;
pub mod picture;
pub mod png_out;
pub mod report;
pub mod tone;
pub mod trap;
pub mod wav;

#[cfg(windows)]
pub mod run;
#[cfg(windows)]
pub mod selftest;
#[cfg(windows)]
pub mod win;
