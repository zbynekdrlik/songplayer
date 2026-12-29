//! #429 / #364: `sp-cast.exe`: the Miracast receiver (Win+K, Android).
//! SongPlayer starts it; all of it lives in `crates/sp-cast` (tested there),
//! this is only the entry point.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    std::process::exit(sp_cast::run_main());
}
