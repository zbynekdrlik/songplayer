//! #415: the web page host. CEF's own `bootstrap.exe`, renamed to
//! `sp-web-host.exe`, loads this DLL from its folder and calls
//! `RunWinMain` in every process of the browser: that is how CEF gives a
//! Windows program its sandbox.
//!
//! It runs in one of two forms. SongPlayer's: the pages and commands come over
//! a pipe (`serve`). The trial's: the host shows one page off-screen, runs a script of
//! clicks and text on it, and writes what it measured (`sp_web_trial`).
//! Neither opens a window or a sound device.
//!
//! - `entry`: the entry point, CEF's start and end;
//! - `app`: the browser's command line; `client`: what CEF tells us and asks;
//! - `refusals`: what a page asks for and does not get;
//! - `state`: what the callbacks share with the trial;
//! - `paint`: one picture; `texture`: a picture that comes as a GPU texture;
//! - `trial`: the script and the report.

#![cfg(windows)]

mod app;
mod client;
mod entry;
mod paint;
mod refusals;
mod serve;
mod state;
mod texture;
mod trial;
